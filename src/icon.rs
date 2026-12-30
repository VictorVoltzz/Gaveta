// FileIcon: widget que desenha ícone, mosaico de miniaturas, matiz e emblema; cache e decodificação.
use std::cell::RefCell;
use gtk::{gdk, gio, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc};

thread_local! { static MOSAIC: std::cell::Cell<(f32, f32, f32)> = std::cell::Cell::new((0.5, 0.42, 1.0)); }

// Centro (x, y), em proporção do ícone, e escala do mosaico. Vale para todos os ícones de pasta.
pub fn set_mosaic(x: f32, y: f32, size: f32) { MOSAIC.with(|m| m.set((x, y, size))); }

// Acha o FileIcon dentro da célula (ShapedBin, overlay do grupo, caixa…). A árvore muda; não assuma o filho direto.
// Posição atual do item no modelo de seleção, achada pela identidade/caminho. A posição guardada no
// ícone no bind fica velha quando o filtro (ou uma inserção/remoção) muda as posições sem religar a
// célula: usar a guardada selecionava outro item (ou nenhum) ao arrastar no modo de pesquisa.
pub fn position_of(sel: &gtk::MultiSelection, info: &gio::FileInfo) -> Option<u32> {
    let path = info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path());
    (0..sel.n_items()).find(|&i| {
        sel.item(i).and_downcast::<gio::FileInfo>().map_or(false, |o| {
            o == *info || (path.is_some()
                && o.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path()) == path)
        })
    })
}

pub fn find_icon(w: &gtk::Widget) -> Option<FileIcon> {
    if let Ok(i) = w.clone().downcast::<FileIcon>() { return Some(i); }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(i) = find_icon(&ch) { return Some(i); }
        c = ch.next_sibling();
    }
    None
}

// Posição das 3 miniaturas (cx, cy, ângulo, lado) para um centro e uma escala.
pub fn mosaic_slots(x: f32, y: f32, size: f32) -> [(f32, f32, f32, f32); 3] {
    SLOTS.map(|(cx, cy, ang, b)| (x + (cx - 0.5) * size, y + (cy - 0.42) * size, ang, b * size))
}

pub struct Raw { w: i32, h: i32, alpha: bool, stride: usize, bytes: glib::Bytes }

// Configuração lida pelas threads de miniatura. Ler o config.toml do disco a cada item (como era antes)
// custava um parse de TOML por arquivo da pasta.
static THUMBS_ON: AtomicBool = AtomicBool::new(true);
static MAX_THUMB_BYTES: AtomicU64 = AtomicU64::new(16 * 1024 * 1024);

pub fn apply_thumb_config(c: &crate::settings::Settings) {
    THUMBS_ON.store(c.show_thumbnails, Relaxed);
    MAX_THUMB_BYTES.store((c.max_thumb_mb as u64).saturating_mul(1024 * 1024), Relaxed);
}

fn raw_of(pb: &gtk::gdk_pixbuf::Pixbuf) -> Raw {
    Raw { w: pb.width(), h: pb.height(), alpha: pb.has_alpha(), stride: pb.rowstride() as usize, bytes: pb.read_pixel_bytes() }
}

// Candidato a miniatura externa no mosaico: (caminho, mime, mtime).
type ExtCand = (std::path::PathBuf, String, i64);

// Roda em thread (pool de decodificação): escolhe até `max` miniaturas da pasta a 128px.
// Imagem/especial decodifica aqui; tipo com thumbnailer externo (vídeo, PDF etc.) entra se já
// estiver no cache, senão volta como candidato para a fila externa — gerar processo externo aqui
// travaria a decodificação das outras células. Candidatos limitados: o mosaico precisa de poucos.
fn scan(dir: std::path::PathBuf, max: usize, live: &AtomicU64, ticket: u64) -> (Vec<Raw>, Vec<ExtCand>) {
    let Ok(rd) = std::fs::read_dir(&dir) else { return (vec![], vec![]) };
    let mut out = vec![];
    let mut ext: Vec<ExtCand> = vec![];
    for e in rd.flatten().take(300) {
        if live.load(Relaxed) != ticket { return (vec![], vec![]); }
        if out.len() == max { break; }
        let p = e.path();
        let mtime = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        if crate::thumbnailer::special_ext(&p) || image_ext(&p) {
            let pb = if crate::thumbnailer::special_ext(&p) {
                crate::thumbnailer::decode_special(&p, 128, mtime)
            } else {
                crate::thumbnailer::decode_native(&p, 128, mtime)
            };
            if let Some(pb) = pb { out.push(raw_of(&pb)); }
            continue;
        }
        // demais tipos só se houver thumbnailer externo instalado para o mime (vídeo, PDF…)
        if ext.len() >= max * 3 { continue; }
        let (ct, _) = gio::content_type_guess(Some(&p), &[]);
        let mime = ct.to_string();
        if mime.is_empty() || !crate::thumbnailer::has_external(&mime) { continue; }
        if let Some(pb) = crate::thumbnailer::cached(&p, 128, mtime) {
            out.push(raw_of(&pb));
        } else if !crate::thumbnailer::recently_failed(&p, mtime) {
            ext.push((p, mime, mtime));
        }
    }
    (out, ext)
}

// Fila externa: completa o mosaico gerando miniaturas (vídeo/PDF) até `max`, com teto de
// tentativas para pasta cheia de arquivo quebrado não ocupar a fila (falha ganha marcador).
// O segundo retorno diz se o teto cortou com candidato sobrando: nesse caso o mosaico pode
// estar parcial (ex.: 2 vídeos bons e 4 quebrados nas 6 tentativas, com vídeo bom depois) e
// quem chama refaz a varredura — os que falharam ganharam marcador e saem da lista, então a
// próxima rodada alcança os candidatos seguintes em vez de guardar o mosaico incompleto.
fn scan_external(mut out: Vec<Raw>, ext: Vec<ExtCand>, max: usize, live: &AtomicU64, ticket: u64) -> (Vec<Raw>, bool) {
    let mut tries = 0;
    let total = ext.len();
    for (p, mime, mtime) in ext {
        if out.len() == max || tries >= max * 2 { break; }
        if live.load(Relaxed) != ticket || !THUMBS_ON.load(Relaxed) { return (vec![], false); }
        tries += 1;
        if let Some(pb) = crate::thumbnailer::generate_external(&p, &mime, 128, mtime) {
            out.push(raw_of(&pb));
        }
    }
    let cut = out.len() < max && tries >= max * 2 && tries < total;
    (out, cut)
}

// Cache em memória das miniaturas já decodificadas (chave: origem + é pasta + mtime + tamanho;
// o tamanho entra porque editar e salvar dentro do mesmo segundo mantém o mtime).
// Por tamanho em bytes, descartando as mais antigas; guarda também "sem imagens" (lista vazia).
type Key = (std::path::PathBuf, bool, i64, i64);
struct TexCache {
    map: std::collections::HashMap<Key, (Vec<gdk::Texture>, usize)>,
    order: std::collections::VecDeque<Key>,
    bytes: usize,
}
const CACHE_LIMIT: usize = 128 * 1024 * 1024;
thread_local! {
    static CACHE: std::cell::RefCell<TexCache> = std::cell::RefCell::new(TexCache {
        map: Default::default(), order: Default::default(), bytes: 0,
    });
}

fn cache_get(k: &Key) -> Option<Vec<gdk::Texture>> {
    CACHE.with(|c| c.borrow().map.get(k).map(|e| e.0.clone()))
}

fn cache_put(k: Key, v: Vec<gdk::Texture>) {
    let sz: usize = v.iter().map(|t| (t.width() * t.height() * 4) as usize).sum();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        match c.map.insert(k.clone(), (v, sz)) {
            Some(old) => c.bytes -= old.1,
            None => c.order.push_back(k),
        }
        c.bytes += sz;
        while c.bytes > CACHE_LIMIT {
            let Some(old) = c.order.pop_front() else { break };
            if let Some(e) = c.map.remove(&old) { c.bytes -= e.1; }
        }
    });
}

// Primeira etapa (pool de decodificação): cache, imagem comum ou mosaico de pasta. Vídeos e afins que
// precisam de thumbnailer externo voltam como `External` para a outra fila.
enum Stage { Done(Vec<Raw>), External, ExternalFolder(Vec<Raw>, Vec<ExtCand>) }

fn image_ext(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map_or(false, |e| {
        matches!(e.to_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "avif" | "heic" | "heif" | "jxl" | "ico" | "svg")
    })
}

// Vale a pena tentar de novo se a miniatura vier vazia? Pasta (mosaico) e arquivo que pode ter
// miniatura (imagem ou thumbnailer externo) sim; arquivo comum não.
fn thumb_retryable(is_dir: bool, mime: &Option<String>, path: &std::path::Path) -> bool {
    if is_dir { return true; }
    let m = mime.as_deref().unwrap_or("");
    m.starts_with("image/") || image_ext(path) || crate::thumbnailer::special_ext(path) || (!m.is_empty() && crate::thumbnailer::has_external(m))
}

// (tamanho, mtime em segundos) para perceber o arquivo/pasta mudando por fora
fn meta_stamp(path: &std::path::Path) -> (u64, i64) {
    std::fs::metadata(path).map_or((0, 0), |m| {
        (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64))
    })
}

fn decode_stage(path: std::path::PathBuf, is_dir: bool, mime: Option<String>, mtime: i64, live: &AtomicU64, ticket: u64) -> Stage {
    if live.load(Relaxed) != ticket || !THUMBS_ON.load(Relaxed) { return Stage::Done(vec![]); } // item já reciclado
    if is_dir {
        let (out, ext) = scan(path, 3, live, ticket);
        return if out.len() < 3 && !ext.is_empty() { Stage::ExternalFolder(out, ext) } else { Stage::Done(out) };
    }
    if let Some(pb) = crate::thumbnailer::cached(&path, 256, mtime) { return Stage::Done(vec![raw_of(&pb)]); }
    let m = mime.as_deref().unwrap_or("");
    // pela extensão também: arquivo que outro programa ainda está escrevendo pode nascer com mime
    // genérico (vazio/octet-stream) e só depois virar imagem de verdade
    if crate::thumbnailer::special_ext(&path) {
        return Stage::Done(crate::thumbnailer::decode_special(&path, 256, mtime).iter().map(raw_of).collect());
    }
    if m.starts_with("image/") || image_ext(&path) {
        // o limite de tamanho vale só para decodificar imagem; cache e vídeos (que o ffmpeg só "pula" no arquivo) não contam
        let max = MAX_THUMB_BYTES.load(Relaxed);
        let is_gif = m == "image/gif" || path.extension().and_then(|e| e.to_str()).map_or(false, |e| e.eq_ignore_ascii_case("gif"));
        if !is_gif && max > 0 && std::fs::metadata(&path).map_or(false, |meta| meta.len() > max) { return Stage::Done(vec![]); }
        return Stage::Done(crate::thumbnailer::decode_native(&path, 256, mtime).iter().map(raw_of).collect());
    }
    if !m.is_empty() && crate::thumbnailer::has_external(m) && !crate::thumbnailer::recently_failed(&path, mtime) {
        return Stage::External;
    }
    Stage::Done(vec![])
}

fn external_stage(path: std::path::PathBuf, mime: String, mtime: i64, live: &AtomicU64, ticket: u64) -> Vec<Raw> {
    if live.load(Relaxed) != ticket || !THUMBS_ON.load(Relaxed) { return vec![]; }
    crate::thumbnailer::generate_external(&path, &mime, 256, mtime).iter().map(raw_of).collect()
}

thread_local! {
    static ICONS: RefCell<Vec<glib::WeakRef<FileIcon>>> = const { RefCell::new(Vec::new()) };
    static CUT: RefCell<std::collections::HashSet<std::path::PathBuf>> = RefCell::new(std::collections::HashSet::new());
}

// Itens recortados: ficam com tracejado e transparência até colar (ou até outra ação de copiar/recortar).
pub fn set_cut_paths(paths: Vec<std::path::PathBuf>) {
    CUT.with(|c| *c.borrow_mut() = paths.into_iter().collect());
    let icons: Vec<FileIcon> = ICONS.with(|v| { v.borrow_mut().retain(|w| w.upgrade().is_some()); v.borrow().iter().filter_map(|w| w.upgrade()).collect() });
    for i in icons { i.update_cut(); }
}

// Atualiza o negrito dos itens fixados nas células já visíveis.
pub fn refresh_pinned() {
    let icons: Vec<FileIcon> = ICONS.with(|v| { v.borrow_mut().retain(|w| w.upgrade().is_some()); v.borrow().iter().filter_map(|w| w.upgrade()).collect() });
    for i in icons {
        if let (Some(info), Some(l)) = (i.info(), i.next_sibling().and_downcast::<gtk::Label>()) { crate::pins::style(&l, &info); }
    }
}

pub(crate) fn hue_matrix(deg: f32, alpha_gain: f32) -> graphene::Matrix {
    let (s, c) = deg.to_radians().sin_cos();
    let r = [
        [0.213 + c * 0.787 - s * 0.213, 0.715 - c * 0.715 - s * 0.715, 0.072 - c * 0.072 + s * 0.928],
        [0.213 - c * 0.213 + s * 0.143, 0.715 + c * 0.285 + s * 0.140, 0.072 - c * 0.072 - s * 0.283],
        [0.213 - c * 0.213 - s * 0.787, 0.715 - c * 0.715 + s * 0.715, 0.072 + c * 0.928 + s * 0.072],
    ];
    let mut m = [0f32; 16]; // column-major
    for i in 0..3 { for j in 0..3 { m[j * 4 + i] = r[i][j]; } }
    m[15] = alpha_gain;
    graphene::Matrix::from_float(m)
}

// Rotação de matiz + brilho (-1 escurece até preto, +1 clareia até branco). Serve para ícones brancos ou pretos,
// onde girar o matiz não muda nada.
pub(crate) fn tint_matrix(deg: f32, bright: f32, alpha_gain: f32) -> (graphene::Matrix, graphene::Vec4) {
    let b = bright.clamp(-1.0, 1.0);
    let base = hue_matrix(deg, 1.0).to_float();
    let mut m = base;
    let k = 1.0 - b.abs();
    for col in 0..3 { for row in 0..3 { m[col * 4 + row] = base[col * 4 + row] * k; } }
    m[15] = alpha_gain;
    (graphene::Matrix::from_float(m), graphene::Vec4::new(b.max(0.0), b.max(0.0), b.max(0.0), 0.0))
}

// ---------- ícones sem cor (brancos, pretos, cinzas) ----------
// Girar o matiz nunca muda um cinza (a rotação é em torno do eixo cinza), então para esses ícones o
// "matiz" vira uma colorização: luminosidade (já com o brilho aplicado) × cor do matiz.
thread_local! { static MONO: RefCell<std::collections::HashMap<String, bool>> = RefCell::new(Default::default()); }

fn pixbuf_is_mono(pb: &gtk::gdk_pixbuf::Pixbuf) -> bool {
    let (n, stride, ch) = (pb.n_channels() as usize, pb.rowstride() as usize, pb.n_channels() as usize);
    let (w, h) = (pb.width() as usize, pb.height() as usize);
    let alpha = pb.has_alpha();
    let px = pb.read_pixel_bytes();
    let d: &[u8] = px.as_ref();
    let (mut sum, mut wsum) = (0f64, 0f64);
    for y in 0..h { for x in 0..w {
        let i = y * stride + x * ch;
        if i + n > d.len() { continue; }
        let a = if alpha { d[i + 3] as f64 / 255.0 } else { 1.0 };
        if a < 0.12 { continue; }
        let (r, g, b) = (d[i] as f64, d[i + 1] as f64, d[i + 2] as f64);
        let c = (r.max(g).max(b) - r.min(g).min(b)) / 255.0;
        sum += c * a; wsum += a;
    } }
    wsum == 0.0 || sum / wsum < 0.07
}

pub fn paintable_is_mono(p: &gdk::Paintable) -> bool {
    let Some(ip) = p.downcast_ref::<gtk::IconPaintable>() else { return false };
    if ip.is_symbolic() { return true; }
    let Some(f) = ip.file() else { return false };
    let key = f.uri().to_string();
    if let Some(v) = MONO.with(|m| m.borrow().get(&key).copied()) { return v; }
    let v = f.path().and_then(|path| gtk::gdk_pixbuf::Pixbuf::from_file_at_size(path, 32, 32).ok()).map_or(false, |pb| pixbuf_is_mono(&pb));
    MONO.with(|m| m.borrow_mut().insert(key, v));
    v
}

// ---------- ícone de arquivos .desktop ----------
// Não é thumbnailer: o `standard::icon` do GIO para um .desktop é sempre o genérico
// (application-x-desktop). Dolphin/Nautilus leem a chave `Icon=` do [Desktop Entry] e mostram o ícone
// do aplicativo (nome no tema de ícones ou caminho de imagem). É isso que `desktop_icon` faz, com cache
// por caminho+mtime+tamanho para não reler o arquivo a cada célula reciclada da grade.
thread_local! {
    static DESKTOP_ICONS: RefCell<std::collections::HashMap<std::path::PathBuf, (i64, i64, Option<gio::Icon>)>> =
        RefCell::new(Default::default());
}

pub fn is_desktop_file(path: &std::path::Path, content_type: Option<&str>) -> bool {
    content_type == Some("application/x-desktop")
        || path.extension().and_then(|e| e.to_str()).map_or(false, |e| e.eq_ignore_ascii_case("desktop"))
}

// Valor de `Icon=` dentro de [Desktop Entry] (o de [Desktop Action …] não conta).
fn desktop_icon_value(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.is_empty() || line.starts_with('#') { continue; }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == "Icon" {
                let value = value.trim().trim_matches('"').trim();
                if !value.is_empty() { return Some(value.to_string()); }
            }
        }
    }
    None
}

// Nomes de ícone antigos às vezes trazem a extensão ("firefox.png"): o tema guarda sem ela. E como o
// GIO faz com os fallbacks padrão de um ThemedIcon, a variante "-symbolic" é a última reserva (um tema
// pode não ter "system-file-manager" colorido, mas ter o simbólico).
fn themed_candidates(name: &str) -> Vec<String> {
    let mut out = vec![name.to_string()];
    if let Some((stem, ext)) = name.rsplit_once('.') {
        if matches!(ext.to_lowercase().as_str(), "png" | "svg" | "xpm" | "ico") && !stem.is_empty() {
            out.push(stem.to_string());
        }
    }
    let symbolic: Vec<String> = out.iter()
        .filter(|n| !n.ends_with("-symbolic"))
        .map(|n| format!("{n}-symbolic"))
        .collect();
    out.extend(symbolic);
    out
}

// Só aceita o ícone se ele existir de verdade (tema ou arquivo); senão vale o genérico, e não um
// "image-missing" no lugar dele.
fn usable_icon(icon: &gio::Icon) -> Option<gio::Icon> {
    if let Some(themed) = icon.downcast_ref::<gio::ThemedIcon>() {
        let theme = gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d))?;
        for name in themed.names() {
            for cand in themed_candidates(&name) {
                if theme.has_icon(&cand) { return Some(gio::ThemedIcon::new(&cand).upcast()); }
            }
        }
        return None;
    }
    if let Some(file_icon) = icon.downcast_ref::<gio::FileIcon>() {
        let ok = file_icon.file().path().map_or(false, |p| p.is_file());
        return ok.then(|| icon.clone());
    }
    Some(icon.clone())
}

fn icon_from_value(value: &str, desktop_path: &std::path::Path) -> Option<gio::Icon> {
    let path = if let Some(rest) = value.strip_prefix("~/") {
        Some(glib::home_dir().join(rest))
    } else if std::path::Path::new(value).is_absolute() {
        Some(std::path::PathBuf::from(value))
    } else if value.contains('/') {
        // caminho relativo: ao lado do próprio .desktop
        desktop_path.parent().map(|d| d.join(value))
    } else {
        None
    };
    if let Some(p) = path {
        return p.is_file().then(|| gio::FileIcon::new(&gio::File::for_path(&p)).upcast());
    }
    let theme = gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d))?;
    themed_candidates(value).into_iter()
        .find(|cand| theme.has_icon(cand))
        .map(|cand| gio::ThemedIcon::new(&cand).upcast())
}

fn read_desktop_icon(path: &std::path::Path) -> Option<gio::Icon> {
    // caminho normal: o GIO já sabe ler o .desktop (Type=Application/Link, Icon= nome ou caminho)
    if let Some(icon) = gio::DesktopAppInfo::from_filename(path).and_then(|app| app.icon()) {
        if let Some(icon) = usable_icon(&icon) { return Some(icon); }
    }
    // reserva: .desktop que o GIO não aceita como aplicativo (sem Exec, Type=Directory…) mas que
    // ainda declara um Icon= — lê a chave direto, como os outros gerenciadores fazem
    if std::fs::metadata(path).map_or(true, |m| m.len() > 2 * 1024 * 1024) { return None; }
    let text = std::fs::read_to_string(path).ok()?;
    icon_from_value(&desktop_icon_value(&text)?, path)
}

// Ícone declarado por um arquivo .desktop, ou None para ficar com o genérico do tipo.
pub fn desktop_icon(path: &std::path::Path, mtime: i64, size: i64) -> Option<gio::Icon> {
    if let Some(icon) = DESKTOP_ICONS.with(|c| {
        c.borrow().get(path).filter(|(m, s, _)| *m == mtime && *s == size).map(|(_, _, i)| i.clone())
    }) {
        return icon;
    }
    let icon = read_desktop_icon(path);
    DESKTOP_ICONS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 1024 { c.clear(); }
        c.insert(path.to_path_buf(), (mtime, size, icon.clone()));
    });
    icon
}

// Detecção pelo que realmente é desenhado (vale para qualquer tema/formato): o ícone é "sem cor" se quase
// todos os pixels visíveis têm saturação baixa. Pequenos detalhes coloridos não atrapalham.
pub fn render_is_mono(r: &gsk::Renderer, p: &gdk::Paintable) -> bool {
    const N: usize = 48;
    let snap = gtk::Snapshot::new();
    p.snapshot(&snap, N as f64, N as f64);
    let Some(node) = snap.to_node() else { return false };
    let tex = r.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, N as f32, N as f32)));
    let mut buf = vec![0u8; N * N * 4];
    tex.download(&mut buf, N * 4);
    let (mut seen, mut gray) = (0u32, 0u32);
    for px in buf.chunks_exact(4) {
        let a = px[3] as f32 / 255.0;
        if a < 0.2 { continue; }
        let (b, g, r) = (px[0] as f32 / 255.0 / a, px[1] as f32 / 255.0 / a, px[2] as f32 / 255.0 / a);
        seen += 1;
        if r.max(g).max(b) - r.min(g).min(b) < 0.12 { gray += 1; }
    }
    seen == 0 || gray as f32 / seen as f32 >= 0.9
}

fn hsv_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h6 = (h.rem_euclid(360.0)) / 60.0;
    let (i, f) = (h6.floor() as i32, h6 - h6.floor());
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i % 6 { 0 => (v, t, p), 1 => (q, v, p), 2 => (p, v, t), 3 => (p, q, v), 4 => (t, p, v), _ => (v, p, q) }
}

// Como `tint_matrix`, mas se o ícone for sem cor (`mono`) o matiz colore em vez de girar.
pub(crate) fn tint_matrix_ex(deg: f32, bright: f32, alpha_gain: f32, mono: bool) -> (graphene::Matrix, graphene::Vec4) {
    let (m0, o0) = tint_matrix(deg, bright, alpha_gain);
    let h = deg.rem_euclid(360.0);
    let sm = (h.min(360.0 - h) / 12.0).clamp(0.0, 1.0); // perto de 0° volta suavemente ao ícone original
    if !mono || sm == 0.0 { return (m0, o0); }
    let b = bright.clamp(-1.0, 1.0);
    let (k, off) = (1.0 - b.abs(), b.max(0.0));
    const FLOOR: f32 = 0.40; // ícone preto vira uma cor escura, não continua preto
    let c = hsv_rgb(h, 0.85, 1.0);
    let c = [c.0, c.1, c.2];
    let lum = [0.2126f32, 0.7152, 0.0722];
    let base = m0.to_float();
    let mut m = base;
    for row in 0..3 { for col in 0..3 {
        let col_m = c[row] * (1.0 - FLOOR) * k * lum[col];
        m[col * 4 + row] = base[col * 4 + row] * (1.0 - sm) + col_m * sm;
    } }
    m[15] = alpha_gain;
    let o = [o0.x(), o0.y(), o0.z()];
    let offs: Vec<f32> = (0..3).map(|r| o[r] * (1.0 - sm) + c[r] * (FLOOR + (1.0 - FLOOR) * off) * sm).collect();
    (graphene::Matrix::from_float(m), graphene::Vec4::new(offs[0], offs[1], offs[2], 0.0))
}

fn paint(s: &gtk::Snapshot, p: &gdk::Paintable, w: f32, h: f32, hue: f32, bright: f32, front: bool, mono: bool) {
    let matrix = hue != 0.0 || bright != 0.0 || front;
    if matrix {
        // Na passada da frente só ficam os pixels quase opacos do ícone (alfa' = 3*alfa - 2):
        // a sombra/borda translúcida do ícone não é somada uma segunda vez sobre as miniaturas.
        let (gain, off) = if front { (3.0, -2.0) } else { (1.0, 0.0) };
        let (mat, mut offv) = tint_matrix_ex(hue, bright, gain, mono);
        offv = graphene::Vec4::new(offv.x(), offv.y(), offv.z(), off);
        s.push_color_matrix(&mat, &offv);
    }
    p.snapshot(s, w as f64, h as f64);
    if matrix { s.pop(); }
}

// (cx, cy, ângulo, lado da caixa) em proporção do ícone
const SLOTS: [(f32, f32, f32, f32); 3] = [(0.36, 0.40, -7.0, 0.38), (0.64, 0.38, 6.0, 0.38), (0.50, 0.46, 0.0, 0.42)];

mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    pub struct FileIcon {
        pub info: RefCell<Option<gio::FileInfo>>,
        pub paintable: RefCell<Option<gdk::Paintable>>,
        pub thumbs: RefCell<Vec<gdk::Texture>>,
        pub is_dir: Cell<bool>,
        pub list_mode: Cell<bool>,
        pub compact_mode: Cell<bool>,
        pub pos: Cell<u32>,
        pub link: RefCell<Option<gdk::Paintable>>,
        pub emblems: RefCell<Vec<gdk::Paintable>>,
        pub size: Cell<i32>,
        pub ticket: Arc<AtomicU64>,
        pub hue_adj: RefCell<Option<gtk::Adjustment>>,
        pub mono: Cell<Option<bool>>, // ícone sem cor (calculado ao desenhar): o matiz colore em vez de girar
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileIcon {
        const NAME: &'static str = "FmFileIcon";
        type Type = super::FileIcon;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for FileIcon {}
    impl WidgetImpl for FileIcon {
        fn measure(&self, _o: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (self.size.get(), self.size.get(), -1, -1)
        }

        fn snapshot(&self, s: &gtk::Snapshot) {
            let o = self.obj();
            let (w, h) = (o.width() as f32, o.height() as f32);
            let Some(p) = self.paintable.borrow().clone() else { return };
            let info = self.info.borrow();
            let attr = |k: &str| info.as_ref().and_then(|i| i.attribute_string(k));
            let hue = if self.is_dir.get() {
                attr("custom::hue").and_then(|v| v.parse::<f32>().ok()).unwrap_or_else(|| {
                    self.hue_adj.borrow().as_ref().map_or(0.0, |a| a.value() as f32)
                })
            } else { 0.0 };
            let bright = if self.is_dir.get() { attr("custom::bright").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0) / 100.0 } else { 0.0 };

            let thumbs = self.thumbs.borrow();
            let is_dir = self.is_dir.get();
            let mono = if is_dir && hue.rem_euclid(360.0) > 0.01 {
                match self.mono.get() {
                    Some(m) => m,
                    None => {
                        let m = o.native().and_then(|n| n.renderer()).map_or_else(|| paintable_is_mono(&p), |r| render_is_mono(&r, &p));
                        self.mono.set(Some(m));
                        m
                    }
                }
            } else { false };
            if !is_dir && !thumbs.is_empty() {
                // arquivo de imagem: a própria miniatura no lugar do ícone genérico
                let tex = &thumbs[0];
                let (tw, th) = (tex.width() as f32, tex.height() as f32);
                let sc = (0.92 * w / tw).min(0.92 * h / th);
                let r = graphene::Rect::new((w - tw * sc) / 2.0, (h - th * sc) / 2.0, tw * sc, th * sc);
                s.push_rounded_clip(&gsk::RoundedRect::from_rect(r.clone(), 3.0));
                s.append_scaled_texture(tex, gsk::ScalingFilter::Trilinear, &r);
                s.pop();
            } else {
                // 1. pasta (tingida pela matriz de matiz)
                paint(s, &p, w, h, hue, bright, false, mono);
            }

            // 2. miniaturas (só em pastas), sem tingir, com alpha preservado
            let (mx, my, ms) = MOSAIC.with(|m| m.get());
            let layout = mosaic_slots(mx, my, ms);
            let slots: &[usize] = if !is_dir { &[] } else { match thumbs.len() { 0 => &[], 1 => &[2], 2 => &[0, 1], _ => &[0, 1, 2] } };
            for (tex, &si) in thumbs.iter().zip(slots) {
                let (cx, cy, ang, bx) = layout[si];
                let (tw, th) = (tex.width() as f32, tex.height() as f32);
                let sc = (bx * w / tw).min(bx * h / th);
                let (dw, dh) = (tw * sc, th * sc);
                let r = graphene::Rect::new(-dw / 2.0, -dh / 2.0, dw, dh);
                s.save();
                s.translate(&graphene::Point::new(cx * w, cy * h));
                s.rotate(ang);
                crate::corners::with_tile_shape(s, &r, o.scale_factor(), |s| s.append_scaled_texture(tex, gsk::ScalingFilter::Trilinear, &r));
                s.restore();
            }

            // 3. "aba da frente": redesenha a metade de baixo para as miniaturas ficarem dentro
            if is_dir && !thumbs.is_empty() {
                s.push_clip(&graphene::Rect::new(0.0, h * 0.58, w, h * 0.42));
                paint(s, &p, w, h, hue, bright, true, mono);
                s.pop();
            }

            // 3b. marcação de link simbólico, canto inferior esquerdo
            if let Some(l) = self.link.borrow().as_ref() {
                let d = w * 0.30;
                s.save();
                s.translate(&graphene::Point::new(w * 0.04, h - d - h * 0.04));
                l.snapshot(s, d as f64, d as f64);
                s.restore();
            }

            // 4. emblemas do usuário (metadata::emblems), nos cantos livres
            const EMBLEM_SLOTS: [(f32, f32); 3] = [(0.66, 0.66), (0.66, 0.04), (0.04, 0.04)];
            for (em, (ex, ey)) in self.emblems.borrow().iter().zip(EMBLEM_SLOTS) {
                let d = w * 0.30;
                s.save();
                s.translate(&graphene::Point::new(ex * w, ey * h));
                em.snapshot(s, d as f64, d as f64);
                s.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct FileIcon(ObjectSubclass<imp::FileIcon>) @extends gtk::Widget;
}

impl FileIcon {
    pub fn new(zoom: &gtk::Adjustment, hue: &gtk::Adjustment) -> Self { Self::build(zoom, hue, false, false) }

    // Para a coluna Nome da lista: ícone menor (16 a 64 px) que acompanha o zoom.
    pub fn new_list(zoom: &gtk::Adjustment, hue: &gtk::Adjustment) -> Self { Self::build(zoom, hue, true, false) }

    pub fn new_compact(zoom: &gtk::Adjustment, hue: &gtk::Adjustment) -> Self { Self::build(zoom, hue, false, true) }

    fn px(&self, z: f64) -> i32 {
        if self.imp().list_mode.get() { (z * 0.35).clamp(16.0, 64.0) as i32 } else if self.imp().compact_mode.get() { (z * 0.32).clamp(20.0, 48.0) as i32 } else { z as i32 }
    }

    pub fn set_pos(&self, p: u32) { self.imp().pos.set(p); }
    pub fn is_list(&self) -> bool { self.imp().list_mode.get() }
    // Miniatura/ícone para a imagem do arrasto (na lista a célula é larga demais para virar imagem)
    pub fn drag_paintable(&self) -> Option<gdk::Paintable> {
        if let Some(t) = self.imp().thumbs.borrow().first() { return Some(t.clone().upcast()); }
        self.imp().paintable.borrow().clone()
    }
    pub fn pos(&self) -> u32 { self.imp().pos.get() }

    fn build(zoom: &gtk::Adjustment, hue: &gtk::Adjustment, list: bool, compact: bool) -> Self {
        let o: Self = glib::Object::new();
        o.imp().hue_adj.replace(Some(hue.clone()));
        o.imp().list_mode.set(list);
        o.imp().compact_mode.set(compact);
        o.imp().size.set(o.px(zoom.value()));
        let w = o.downgrade();
        zoom.connect_value_changed(move |z| {
            if let Some(o) = w.upgrade() { o.imp().size.set(o.px(z.value())); o.queue_resize(); }
        });
        let w = o.downgrade();
        hue.connect_value_changed(move |_| { if let Some(o) = w.upgrade() { o.queue_draw(); } });
        ICONS.with(|v| v.borrow_mut().push(o.downgrade()));
        o
    }

    // Marca (ou desmarca) a célula que contém este ícone conforme o item esteja recortado.
    pub fn update_cut(&self) {
        let cut = self.info()
            .and_then(|i| i.attribute_object("standard::file").and_downcast::<gio::File>())
            .and_then(|f| f.path())
            .map_or(false, |p| CUT.with(|c| c.borrow().contains(&p)));
        if let Some(parent) = self.parent() {
            if cut { parent.add_css_class("gv-cut"); } else { parent.remove_css_class("gv-cut"); }
        }
    }

    pub fn bind_info(&self, info: &gio::FileInfo) {
        if info.file_type() == gio::FileType::Directory {
            if let Some(t) = info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path()).and_then(|p| crate::foldercolors::get(&p)) {
                info.set_attribute_string("custom::hue", &t.hue.to_string());
                info.set_attribute_string("custom::bright", &t.bright.to_string());
            }
        }
        defer_update_cut(self);
        let imp = self.imp();
        let is_dir = info.file_type() == gio::FileType::Directory;
        let is_hidden = info.display_name().starts_with('.');
        self.set_opacity(if is_hidden { 0.5 } else { 1.0 });
        imp.info.replace(Some(info.clone()));
        imp.is_dir.set(is_dir);
        // emblema de link simbólico (se o tema de ícones tiver)
        let in_favorites = info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path()).map_or(false, |p| crate::favorites::in_dir(&p) || crate::network::in_dir(&p));
        let link = if info.is_symlink() && !in_favorites {
            gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d)).filter(|t| t.has_icon("emblem-symbolic-link")).map(|t| {
                t.lookup_icon("emblem-symbolic-link", &[], 32, self.scale_factor(), gtk::TextDirection::None, gtk::IconLookupFlags::empty())
                    .upcast::<gdk::Paintable>()
            })
        } else { None };
        imp.link.replace(link);
        imp.thumbs.borrow_mut().clear();
        let file_path = info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path());
        let mime = if is_dir { None } else { info.content_type().map(|c| c.to_string()) };
        let mtime = info.modification_date_time().map_or(0, |d| d.to_unix());
        // .desktop (ou link para um): o ícone é o `Icon=` dele, não o genérico do tipo.
        // symlink_target(), e não attribute_string("standard::symlink-target"): o atributo é
        // byte-string, e lê-lo como string gera GLib-GIO-CRITICAL a cada link exibido. E só com o
        // atributo presente: sem ele (arquivo comum) o próprio symlink_target() também reclama.
        let link_target_desktop = info.has_attribute("standard::symlink-target")
            && info.symlink_target().map_or(false, |t| is_desktop_file(&t, None));
        let is_desktop = !is_dir && (link_target_desktop
            || file_path.as_deref().map_or(false, |p| is_desktop_file(p, mime.as_deref())));
        // entrada da Rede (Bluetooth, SMB…): ícone próprio da entrada, não o genérico de arquivo de texto
        let net_entry = file_path.as_deref().and_then(crate::network::entry_id);
        let gicon = if let Some(id) = &net_entry {
            crate::network::entry_icons(id).map(|names| crate::icons::themed(names, false).upcast::<gio::Icon>())
        } else if is_desktop {
            file_path.as_deref().and_then(|p| desktop_icon(p, mtime, info.size())).or_else(|| info.icon())
        } else {
            info.icon()
        };
        if let (Some(gicon), Some(display)) = (gicon, gdk::Display::default()) {
            let theme = gtk::IconTheme::for_display(&display);
            let p = theme.lookup_by_gicon(&gicon, 128, self.scale_factor(), gtk::TextDirection::None, gtk::IconLookupFlags::empty());
            let p: gdk::Paintable = p.upcast();
            imp.mono.set(None);
            imp.paintable.replace(Some(p));
        }
        // ícone personalizado (Propriedades ▸ Alterar ícone)
        if let Some(uri) = info.attribute_string("metadata::custom-icon").filter(|u| !u.is_empty()) {
            if let Ok(t) = gdk::Texture::from_file(&gio::File::for_uri(&uri)) { imp.mono.set(None); imp.paintable.replace(Some(t.upcast())); }
        }
        // regras de plugins (ícone e emblemas de pasta); o ícone próprio do usuário tem prioridade
        let look = if is_dir {
            info.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|f| f.path()).and_then(|p| crate::plugins::folder_look(&p))
        } else { None };
        if let Some(src) = look.as_ref().and_then(|l| l.icon.as_ref()).filter(|_| info.attribute_string("metadata::custom-icon").map_or(true, |u| u.is_empty())) {
            let pa: Option<gdk::Paintable> = match src {
                crate::plugins::IconSrc::File(f) => crate::plugins::file_paintable(f, 256),
                crate::plugins::IconSrc::Name(n) => gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d)).filter(|t| t.has_icon(n)).map(|t| {
                    t.lookup_icon(n, &[], 128, self.scale_factor(), gtk::TextDirection::None, gtk::IconLookupFlags::empty()).upcast::<gdk::Paintable>()
                }),
            };
            if let Some(p) = pa { imp.mono.set(None); imp.paintable.replace(Some(p)); }
        }
        // emblemas (metadata::emblems + os das regras de plugins)
        let mut names: Vec<String> = info.attribute_stringv("metadata::emblems").iter().map(|n| n.to_string()).collect();
        if let Some(l) = &look { for e in &l.emblems { if !names.contains(e) { names.push(e.clone()); } } }
        names.truncate(3);
        let ems: Vec<gdk::Paintable> = match gdk::Display::default() {
            Some(d) if !names.is_empty() => {
                let theme = gtk::IconTheme::for_display(&d);
                names.iter().filter(|n| theme.has_icon(n)).map(|n| {
                    theme.lookup_icon(n, &[], 32, self.scale_factor(), gtk::TextDirection::None, gtk::IconLookupFlags::empty()).upcast::<gdk::Paintable>()
                }).collect()
            }
            _ => vec![],
        };
        imp.emblems.replace(ems);
        let ticket = imp.ticket.fetch_add(1, Relaxed) + 1; // invalida o trabalho do item anterior
        let live = imp.ticket.clone();
        self.queue_draw();
        // .desktop não passa pelo pipeline de miniaturas: uma miniatura em cache (ou de thumbnailer
        // externo) desenharia por cima do ícone do aplicativo
        if is_desktop || net_entry.is_some() { return; }
        if let Some(path) = file_path {
            let key = (path.clone(), is_dir, mtime, info.size());
            if let Some(tex) = cache_get(&key) {
                // já está em memória: aparece na hora, sem atraso nem thread
                imp.thumbs.replace(tex);
                self.queue_draw();
                return;
            }
            let this = self.clone();
            glib::spawn_future_local(async move {
                use crate::thumbpool::{submit, Kind};
                // Um arquivo adicionado por outro programa aparece na pasta (DirectoryList monitorado)
                // muitas vezes ainda sendo escrito: a primeira decodificação falha ou o mime ainda é
                // genérico, e ninguém liga a célula de novo quando ele termina — ficava sem miniatura
                // até o F5 (colar funcionava porque o arquivo já chega pronto). Então, se vier vazio
                // e o item pode ter miniatura, espera e tenta de novo quando tamanho/mtime mudarem
                // (e algumas vezes mesmo sem mudar, para falha passageira), até a célula ser reciclada.
                let (mut mime, mut mtime, mut key) = (mime, mtime, key);
                // arquivo recém-chegado/modificado: mesmo com miniatura "pronta" pode ser de um
                // arquivo ainda parcial (PNG truncado decodifica pela metade, sem erro); vigia
                // mudanças por um tempo e refaz se o arquivo mudar por fora
                let now_secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                let watch = thumb_retryable(is_dir, &mime, &path) && (now_secs - mtime).abs() <= 15;
                let mut stamp = meta_stamp(&path);
                let mut idle_tries = 0;
                let mut waits = 0;
                let mut folder_retries = 0;
                'outer: loop {
                    let (p1, m1, l1) = (path.clone(), mime.clone(), live.clone());
                    let Ok(stage) = submit(Kind::Decode, move || decode_stage(p1, is_dir, m1, mtime, &l1, ticket)).await else { return };
                    if this.imp().ticket.load(Relaxed) != ticket { return; }
                    let (raws, mosaic_cut) = match stage {
                        Stage::Done(r) => (r, false),
                        Stage::External => {
                            let (p2, m, l2) = (path.clone(), mime.clone().unwrap_or_default(), live.clone());
                            let Ok(r) = submit(Kind::External, move || external_stage(p2, m, mtime, &l2, ticket)).await else { return };
                            (r, false)
                        }
                        Stage::ExternalFolder(out, ext) => {
                            let l2 = live.clone();
                            let Ok(r) = submit(Kind::External, move || scan_external(out, ext, 3, &l2, ticket)).await else { return };
                            r
                        }
                    };
                    if this.imp().ticket.load(Relaxed) != ticket { return; }
                    // mosaico parcial cortado pelo teto de tentativas: refaz a varredura (os
                    // quebrados já têm marcador e não voltam) em vez de guardar incompleto
                    if mosaic_cut && folder_retries < 2 {
                        folder_retries += 1;
                        continue 'outer;
                    }
                    if !raws.is_empty() {
                        let tex: Vec<gdk::Texture> = raws.iter().map(|r| {
                            let fmt = if r.alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                            gdk::MemoryTexture::new(r.w, r.h, fmt, &r.bytes, r.stride).upcast::<gdk::Texture>()
                        }).collect();
                        cache_put(key.clone(), tex.clone());
                        this.imp().thumbs.replace(tex);
                        this.queue_draw();
                        if !watch { return; }
                        loop {
                            if waits >= 180 { return; }
                            glib::timeout_future_seconds(1).await;
                            waits += 1;
                            if this.imp().ticket.load(Relaxed) != ticket { return; }
                            let now = meta_stamp(&path);
                            if now != stamp {
                                stamp = now;
                                idle_tries = 0;
                                mtime = now.1;
                                key = (path.clone(), is_dir, mtime, now.0 as i64);
                                if let Ok(i) = gio::File::for_path(&path).query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
                                    mime = i.content_type().map(|c| c.to_string());
                                }
                                continue 'outer;
                            }
                        }
                    }
                    // vazio: não guarda no cache (era o que prendia o item sem miniatura mesmo no F5
                    // dentro do mesmo segundo) e tenta de novo se fizer sentido
                    if !thumb_retryable(is_dir, &mime, &path) { return; }
                    // espera o arquivo mudar (escrita externa pode demorar); sem mudança, só mais
                    // algumas tentativas e depois só observa, até 3 minutos ou a célula reciclar
                    loop {
                        if waits >= 180 { return; }
                        glib::timeout_future_seconds(1).await;
                        waits += 1;
                        if this.imp().ticket.load(Relaxed) != ticket { return; }
                        let now = meta_stamp(&path);
                        if now != stamp {
                            // mudou por fora: mime e mtime novos (o de nascimento pode ser genérico)
                            stamp = now;
                            idle_tries = 0;
                            mtime = now.1;
                            key = (path.clone(), is_dir, mtime, now.0 as i64);
                            if let Ok(i) = gio::File::for_path(&path).query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
                                mime = i.content_type().map(|c| c.to_string());
                            }
                            break;
                        }
                        idle_tries += 1;
                        if idle_tries <= 3 { break; }
                    }
                }
            });
        }
    }

    pub fn info(&self) -> Option<gio::FileInfo> {
        self.imp().info.borrow().clone()
    }

    pub fn cancel(&self) {
        self.imp().ticket.fetch_add(1, Relaxed);
    }

    // Cor da pasta (matiz 0–360 e brilho -100…100); `None` volta ao padrão. Fica salva em colors.toml.
    pub fn set_tint(&self, v: Option<(f32, f32)>) {
        let path = self.info().and_then(|i| i.attribute_object("standard::file").and_downcast::<gio::File>()).and_then(|f| f.path());
        if let Some(i) = self.imp().info.borrow().as_ref() {
            match v {
                Some((h, b)) => { i.set_attribute_string("custom::hue", &h.to_string()); i.set_attribute_string("custom::bright", &b.to_string()); }
                None => { i.remove_attribute("custom::hue"); i.remove_attribute("custom::bright"); }
            }
        }
        if let Some(p) = path { crate::foldercolors::set(&p, v.map(|(hue, bright)| crate::foldercolors::Tint { hue, bright })); }
        self.queue_draw();
    }
}

// o `info` ainda não está guardado quando o bind começa: confere o estado de recorte logo depois
fn defer_update_cut(i: &FileIcon) {
    let w = i.downgrade();
    glib::idle_add_local_once(move || { if let Some(i) = w.upgrade() { i.update_cut(); } });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_icon_comes_from_desktop_entry_only() {
        let text = "[Desktop Action new]\nIcon=action-icon\n\n[Desktop Entry]\nType=Application\n# Icon=comentado\nIcon = firefox \n\n[Desktop Action other]\nIcon=other-icon\n";
        assert_eq!(desktop_icon_value(text).as_deref(), Some("firefox"));
        assert_eq!(desktop_icon_value("[Desktop Entry]\nName=Sem ícone\n"), None);
        assert_eq!(desktop_icon_value("Icon=fora-da-secao\n"), None);
    }

    #[test]
    fn themed_candidates_strip_image_extension() {
        assert_eq!(themed_candidates("firefox.png"), vec!["firefox.png", "firefox", "firefox.png-symbolic", "firefox-symbolic"]);
        assert_eq!(themed_candidates("org.mozilla.firefox"), vec!["org.mozilla.firefox", "org.mozilla.firefox-symbolic"]);
        assert_eq!(themed_candidates("folder-symbolic"), vec!["folder-symbolic"]);
    }

    #[test]
    fn desktop_file_detection() {
        assert!(is_desktop_file(std::path::Path::new("/x/app.desktop"), None));
        assert!(is_desktop_file(std::path::Path::new("/x/APP.DESKTOP"), None));
        assert!(is_desktop_file(std::path::Path::new("/x/app"), Some("application/x-desktop")));
        assert!(!is_desktop_file(std::path::Path::new("/x/app.txt"), Some("text/plain")));
    }
}
