// Cantos personalizados. O CSS do GTK só faz retângulos (retos ou arredondados), então o Gaveta desenha a forma:
// `ShapedBin` envolve cada área, recorta o fundo e o conteúdo com uma máscara montada pelas peças de um SVG
// (estilo FrameSvg do KDE) e desenha as peças por cima.
//
// Formato de um preset (pasta com `corner.svg` + `corner.toml`):
//  · `decoration-{top-left,top-right,bottom-left,bottom-right}`: cantos, todos N×N (N = espessura das faixas).
//  · `decoration-{top,bottom,left,right}`: bordas (opcionais); esticadas entre os cantos. Sem borda, a faixa é cheia.
//  · `<id>-mask` (opcional): a forma (preenchida) usada para recortar; sem ela a própria peça serve de máscara.
//    A peça sem sufixo é só o que é desenhado por cima (contorno).
//  · `corner.toml`: name, description e margins = [esq, topo, dir, base] (espaço do conteúdo, ≠ tamanho das peças).
use crate::settings::Settings;
use gtk::{gdk, glib, gsk, prelude::*, subclass::prelude::*};
use std::{cell::RefCell, collections::HashMap, path::{Path, PathBuf}, rc::Rc};

const PIECE_IDS: [&str; 8] = [
    "top-left", "top-right", "bottom-left", "bottom-right", "top", "bottom", "left", "right",
];

const BUILTIN: [(&str, &str, Option<&str>); 10] = [
    ("square", include_str!("../corners/square/corner.toml"), None),
    ("rounded", include_str!("../corners/rounded/corner.toml"), Some(include_str!("../corners/rounded/corner.svg"))),
    ("chamfer", include_str!("../corners/chamfer/corner.toml"), Some(include_str!("../corners/chamfer/corner.svg"))),
    ("stairs", include_str!("../corners/stairs/corner.toml"), Some(include_str!("../corners/stairs/corner.svg"))),
    ("sphere", include_str!("../corners/sphere/corner.toml"), Some(include_str!("../corners/sphere/corner.svg"))),
    ("spade", include_str!("../corners/spade/corner.toml"), Some(include_str!("../corners/spade/corner.svg"))),
    ("club", include_str!("../corners/club/corner.toml"), Some(include_str!("../corners/club/corner.svg"))),
    ("heart", include_str!("../corners/heart/corner.toml"), Some(include_str!("../corners/heart/corner.svg"))),
    ("diamond", include_str!("../corners/diamond/corner.toml"), Some(include_str!("../corners/diamond/corner.svg"))),
    ("shadow", include_str!("../corners/shadow/corner.toml"), Some(include_str!("../corners/shadow/corner.svg"))),
];

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Meta {
    name: String,
    description: String,
    margins: [i32; 4],
}

// Uma peça já rasterizada na escala do monitor: textura de desenho e de máscara.
struct Piece {
    draw: Option<gdk::Texture>,
    mask: Option<gdk::Texture>,
    w: f32, // tamanho lógico
    h: f32,
}

struct Textures {
    n: f32,
    corners: [Option<Piece>; 4],
    edges: [Option<Piece>; 4],
    fx_corners: [Option<Piece>; 4], // peças `-effect`: ficam FORA da caixa e não contam no espaço do layout
    fx_edges: [Option<Piece>; 4],
}

pub struct Preset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    margins: [i32; 4],
    tree: Option<resvg::usvg::Tree>,
    cache: RefCell<HashMap<i32, Rc<Textures>>>,
}

fn render_piece(tree: &resvg::usvg::Tree, id: &str, scale: f32, dev: f32) -> Option<(gdk::Texture, f32, f32)> {
    let node = tree.node_by_id(id)?;
    let bbox = node.abs_layer_bounding_box()?;
    let (pw, ph) = ((bbox.width() * scale).ceil().max(1.0) as u32, (bbox.height() * scale).ceil().max(1.0) as u32);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw, ph)?;
    // escala exata até a última linha/coluna de pixels: sem frestas entre peças vizinhas
    let (sx, sy) = (pw as f32 / bbox.width(), ph as f32 / bbox.height());
    let _ = scale;
    resvg::render_node(node, resvg::tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut())?;
    let bytes = glib::Bytes::from(pixmap.data());
    let tex = gdk::MemoryTexture::new(pw as i32, ph as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, &bytes, pw as usize * 4);
    Some((tex.upcast(), pw as f32 / dev, ph as f32 / dev)) // tamanho lógico (já com o zoom)
}

impl Preset {
    fn parse(id: &str, toml_src: &str, svg: Option<&[u8]>, builtin: bool) -> Option<Rc<Preset>> {
        let meta: Meta = toml::from_str(toml_src).unwrap_or_default();
        let tree = match svg {
            Some(b) => Some(resvg::usvg::Tree::from_data(b, &resvg::usvg::Options::default()).ok()?),
            None => None,
        };
        Some(Rc::new(Preset {
            id: id.to_string(),
            name: if meta.name.is_empty() { id.to_string() } else { meta.name },
            description: meta.description,
            builtin,
            margins: meta.margins,
            tree,
            cache: RefCell::new(HashMap::new()),
        }))
    }

    // `square` não tem SVG: só deixa os cantos retos.
    fn has_shape(&self) -> bool { self.tree.is_some() }

    fn textures(&self, scale: i32, zoom: f32) -> Option<Rc<Textures>> {
        let tree = self.tree.as_ref()?;
        let key = scale * 1000 + (zoom * 100.0) as i32;
        if let Some(t) = self.cache.borrow().get(&key) { return Some(t.clone()); }
        let dev = scale.max(1) as f32;
        let s = dev * zoom;
        let piece = |id: &str| -> Option<Piece> {
            let mask = render_piece(tree, &format!("decoration-{id}-mask"), s, dev);
            let draw = render_piece(tree, &format!("decoration-{id}"), s, dev);
            let (w, h) = draw.as_ref().or(mask.as_ref()).map(|(_, w, h)| (*w, *h))?;
            Some(Piece { draw: draw.map(|d| d.0), mask: mask.map(|m| m.0), w, h })
        };
        let fx = |id: &str| -> Option<Piece> {
            let (tex, w, h) = render_piece(tree, &format!("decoration-{id}-effect"), s, dev)?;
            Some(Piece { draw: Some(tex), mask: None, w, h })
        };
        let mut corners: [Option<Piece>; 4] = Default::default();
        let mut edges: [Option<Piece>; 4] = Default::default();
        let mut fx_corners: [Option<Piece>; 4] = Default::default();
        let mut fx_edges: [Option<Piece>; 4] = Default::default();
        for (i, id) in PIECE_IDS.iter().enumerate() {
            if i < 4 { corners[i] = piece(id); fx_corners[i] = fx(id); } else { edges[i - 4] = piece(id); fx_edges[i - 4] = fx(id); }
        }
        let n = corners.iter().flatten().map(|c| c.w.max(c.h)).fold(0.0, f32::max);
        let t = Rc::new(Textures { n, corners, edges, fx_corners, fx_edges });
        self.cache.borrow_mut().insert(key, t.clone());
        Some(t)
    }
}

// ---------------------------------------------------------------- catálogo de presets

thread_local! {
    static CATALOG: RefCell<Option<Vec<Rc<Preset>>>> = const { RefCell::new(None) };
    static AREAS: RefCell<Vec<(String, glib::WeakRef<ShapedBin>)>> = const { RefCell::new(Vec::new()) };
    static TILE_PRESET: RefCell<Option<Rc<Preset>>> = const { RefCell::new(None) };
    static TILE_BLEND: RefCell<String> = const { RefCell::new(String::new()) };
    static GRIDS: RefCell<Vec<glib::WeakRef<gtk::Widget>>> = const { RefCell::new(Vec::new()) };
    static LAST_CFG: RefCell<Option<Settings>> = const { RefCell::new(None) }; // para widgets criados depois (células da grade)
    static SEL_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn user_dir() -> PathBuf { glib::user_data_dir().join("gaveta").join("corners") }

fn load_dir(dir: &Path, out: &mut Vec<Rc<Preset>>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for d in dirs {
        let id = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tm = std::fs::read_to_string(d.join("corner.toml")).unwrap_or_default();
        let svg = std::fs::read(d.join("corner.svg")).ok();
        if let Some(p) = Preset::parse(&id, &tm, svg.as_deref(), false) {
            out.retain(|o| o.id != p.id); // o do usuário/tema substitui o embutido de mesmo nome
            out.push(p);
        }
    }
}

pub fn presets() -> Vec<Rc<Preset>> {
    if let Some(v) = CATALOG.with(|c| c.borrow().clone()) { return v; }
    let mut v: Vec<Rc<Preset>> = BUILTIN.iter().filter_map(|(id, tm, svg)| Preset::parse(id, tm, svg.map(str::as_bytes), true)).collect();
    load_dir(&user_dir(), &mut v);
    for d in theme_dirs() { load_dir(&d.join("corners"), &mut v); }
    CATALOG.with(|c| *c.borrow_mut() = Some(v.clone()));
    v
}

pub fn reload_catalog() { CATALOG.with(|c| *c.borrow_mut() = None); }

pub fn find(id: &str) -> Option<Rc<Preset>> { presets().into_iter().find(|p| p.id == id) }

// Nome mostrado ao usuário: traduzido para os embutidos, o do corner.toml para os demais.
pub fn display_name(p: &Preset) -> String {
    if p.builtin {
        let key = format!("corner_{}", p.id);
        let t = crate::i18n::tr(&key);
        if t != key { return t; }
    }
    p.name.clone()
}

// ---------------------------------------------------------------- tema

fn theme_name(cfg: &Settings) -> String {
    if !cfg.gtk_theme.is_empty() { return cfg.gtk_theme.clone(); }
    gtk::Settings::default().and_then(|s| s.gtk_theme_name()).map(|s| s.to_string()).unwrap_or_default()
}

// Onde o estilo de cantos do tema atual é procurado (e gravado): a pasta `gaveta/` do próprio tema ou, se o
// tema não for gravável, ~/.config/gaveta/themes/<tema>/.
fn theme_dirs() -> Vec<PathBuf> {
    let name = theme_name(&Settings::load());
    if name.is_empty() { return vec![]; }
    let mut v = vec![
        glib::home_dir().join(".themes").join(&name).join("gaveta"),
        glib::user_data_dir().join("themes").join(&name).join("gaveta"),
    ];
    v.extend(glib::system_data_dirs().into_iter().map(|d| d.join("themes").join(&name).join("gaveta")));
    v.push(glib::user_config_dir().join("gaveta").join("themes").join(&name));
    v.into_iter().filter(|d| d.is_dir()).collect()
}

#[derive(serde::Deserialize, serde::Serialize, Default)]
#[serde(default)]
struct ThemeCorners { areas: HashMap<String, String>, blends: HashMap<String, String> }

fn theme_areas() -> Option<ThemeCorners> {
    theme_dirs().iter().find_map(|d| std::fs::read_to_string(d.join("corners.toml")).ok().and_then(|t| toml::from_str(&t).ok()))
}

// Grava o estilo atual no tema (ou em ~/.config/gaveta/themes/<tema>/ se o tema não for gravável).
pub fn save_to_theme(cfg: &Settings) -> Result<PathBuf, String> {
    let name = theme_name(cfg);
    if name.is_empty() { return Err("sem tema".into()); }
    let candidates = [
        glib::home_dir().join(".themes").join(&name),
        glib::user_data_dir().join("themes").join(&name),
    ];
    let base = candidates.iter().find(|d| d.is_dir()).map(|d| d.join("gaveta"))
        .unwrap_or_else(|| glib::user_config_dir().join("gaveta").join("themes").join(&name));
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let areas: HashMap<String, String> = cfg.corner_areas.clone();
    let blends: HashMap<String, String> = cfg.corner_blends.clone();
    let t = toml::to_string_pretty(&ThemeCorners { areas: areas.clone(), blends }).map_err(|e| e.to_string())?;
    std::fs::write(base.join("corners.toml"), t).map_err(|e| e.to_string())?;
    // copia os presets usados que não são embutidos (para o tema carregar o próprio estilo)
    for id in areas.values().collect::<std::collections::HashSet<_>>() {
        if let Some(p) = find(id).filter(|p| !p.builtin) {
            let src = user_dir().join(&p.id);
            if src.is_dir() {
                let dst = base.join("corners").join(&p.id);
                let _ = std::fs::create_dir_all(&dst);
                for f in ["corner.svg", "corner.toml"] { let _ = std::fs::copy(src.join(f), dst.join(f)); }
            }
        }
    }
    Ok(base)
}

// ---------------------------------------------------------------- áreas

// (id interno, chave de tradução)
pub const AREA_LIST: [(&str, &str); 10] = [
    ("sidebar", "corner_area_sidebar"),
    ("files", "corner_area_files"),
    ("preview", "corner_area_preview"),
    ("toolbar", "corner_area_toolbar"),
    ("pathbar", "corner_area_pathbar"),
    ("views", "corner_area_views"),
    ("sidebar_buttons", "corner_area_sidebar_buttons"),
    ("zoom", "corner_area_zoom"),
    ("selection", "corner_area_selection"),
    ("mosaic", "corner_area_mosaic"),
];

// Modos de mesclagem das peças do SVG sobre o fundo/conteúdo da área (GSK). "screen" é o mais perto do
// aditivo que o GSK oferece: clareia como luz somada, sem estourar.
pub const BLEND_MODES: [(&str, &str); 16] = [
    ("normal", "blend_normal"),
    ("multiply", "blend_multiply"),
    ("screen", "blend_screen"),
    ("overlay", "blend_overlay"),
    ("darken", "blend_darken"),
    ("lighten", "blend_lighten"),
    ("color-dodge", "blend_color_dodge"),
    ("color-burn", "blend_color_burn"),
    ("hard-light", "blend_hard_light"),
    ("soft-light", "blend_soft_light"),
    ("difference", "blend_difference"),
    ("exclusion", "blend_exclusion"),
    ("color", "blend_color"),
    ("hue", "blend_hue"),
    ("saturation", "blend_saturation"),
    ("luminosity", "blend_luminosity"),
];

pub fn blend_mode(id: &str) -> gsk::BlendMode {
    match id {
        "multiply" => gsk::BlendMode::Multiply,
        "screen" => gsk::BlendMode::Screen,
        "overlay" => gsk::BlendMode::Overlay,
        "darken" => gsk::BlendMode::Darken,
        "lighten" => gsk::BlendMode::Lighten,
        "color-dodge" => gsk::BlendMode::ColorDodge,
        "color-burn" => gsk::BlendMode::ColorBurn,
        "hard-light" => gsk::BlendMode::HardLight,
        "soft-light" => gsk::BlendMode::SoftLight,
        "difference" => gsk::BlendMode::Difference,
        "exclusion" => gsk::BlendMode::Exclusion,
        "color" => gsk::BlendMode::Color,
        "hue" => gsk::BlendMode::Hue,
        "saturation" => gsk::BlendMode::Saturation,
        "luminosity" => gsk::BlendMode::Luminosity,
        _ => gsk::BlendMode::Default,
    }
}

fn resolve_blend(cfg: &Settings, area: &str) -> String {
    match cfg.corner_mode.as_str() {
        "custom" => cfg.corner_blends.get(area).cloned().unwrap_or_else(|| "normal".into()),
        "theme" => theme_areas().and_then(|t| t.blends.get(area).cloned()).unwrap_or_else(|| "normal".into()),
        _ => "normal".into(),
    }
}

fn resolve(cfg: &Settings, area: &str) -> Option<Rc<Preset>> {
    match cfg.corner_mode.as_str() {
        "custom" => cfg.corner_areas.get(area).and_then(|id| find(id)),
        "theme" => theme_areas().and_then(|t| t.areas.get(area).cloned()).and_then(|id| find(&id)),
        _ => None, // "css": o que o tema desenha
    }
}

// Grades de arquivos: com o realce do item selecionado personalizado, o realce padrão do GTK sai de cena.
pub fn register_grid(w: &impl IsA<gtk::Widget>) {
    GRIDS.with(|g| g.borrow_mut().push(w.as_ref().downgrade()));
    if SEL_ON.with(|s| s.get()) { w.as_ref().add_css_class("gv-shapedsel"); }
}

pub fn apply_all(cfg: &Settings) {
    TILE_PRESET.with(|p| *p.borrow_mut() = resolve(cfg, "mosaic"));
    TILE_BLEND.with(|b| *b.borrow_mut() = resolve_blend(cfg, "mosaic"));
    let sel = resolve(cfg, "selection").is_some();
    SEL_ON.with(|s| s.set(sel));
    LAST_CFG.with(|c| *c.borrow_mut() = Some(cfg.clone()));
    GRIDS.with(|g| for w in g.borrow().iter().filter_map(|w| w.upgrade()) { if sel { w.add_css_class("gv-shapedsel"); } else { w.remove_css_class("gv-shapedsel"); } });
    AREAS.with(|a| {
        a.borrow_mut().retain(|(_, w)| w.upgrade().is_some());
        for (area, w) in a.borrow().iter() {
            if let Some(b) = w.upgrade() { b.set_preset(resolve(cfg, area)); b.set_blend(&resolve_blend(cfg, area)); }
        }
    });
}

// ---------------------------------------------------------------- ShapedBin


// Desenha efeitos (fora da caixa), conteúdo recortado pela máscara das peças e o contorno por cima;
// com modo de mesclagem, o conteúdo vira a imagem de baixo e as peças (efeitos + contorno) a de cima.
fn paint_shaped(snapshot: &gtk::Snapshot, t: &Textures, w: f32, h: f32, blend: gsk::BlendMode, body: &dyn Fn(&gtk::Snapshot)) {
    let n = t.n;
    let black = gdk::RGBA::BLACK;
    let rect = |x: f32, y: f32, w: f32, h: f32| gtk::graphene::Rect::new(x, y, w, h);
    let tex_at = |snapshot: &gtk::Snapshot, tex: &gdk::Texture, r: gtk::graphene::Rect| {
        snapshot.append_scaled_texture(tex, gsk::ScalingFilter::Linear, &r);
    };
    let band = |i: usize| -> gtk::graphene::Rect {
        match i { 0 => rect(n, 0.0, w - 2.0 * n, n), 1 => rect(n, h - n, w - 2.0 * n, n), 2 => rect(0.0, n, n, h - 2.0 * n), _ => rect(w - n, n, n, h - 2.0 * n) }
    };
    let corner_rect = |i: usize| match i { 0 => rect(0.0, 0.0, n, n), 1 => rect(w - n, 0.0, n, n), 2 => rect(0.0, h - n, n, n), _ => rect(w - n, h - n, n, n) };

    // efeitos: brilho/sombra por fora da caixa (não entram no cálculo do espaço)
    let fx = |snapshot: &gtk::Snapshot| {
        for (i, p) in t.fx_corners.iter().enumerate() {
            let Some(p) = p else { continue };
            let Some(d) = p.draw.as_ref() else { continue };
            let r = match i { 0 => rect(-p.w, -p.h, p.w, p.h), 1 => rect(w, -p.h, p.w, p.h), 2 => rect(-p.w, h, p.w, p.h), _ => rect(w, h, p.w, p.h) };
            tex_at(snapshot, d, r);
        }
        for (i, p) in t.fx_edges.iter().enumerate() {
            let Some(p) = p else { continue };
            let Some(d) = p.draw.as_ref() else { continue };
            let r = match i { 0 => rect(0.0, -p.h, w, p.h), 1 => rect(0.0, h, w, p.h), 2 => rect(-p.w, 0.0, p.w, h), _ => rect(w, 0.0, p.w, h) };
            tex_at(snapshot, d, r);
        }
    };

    // fundo e conteúdo recortados pela máscara das peças (centro cheio + faixas + cantos).
    // push_mask também pede dois pop(): o primeiro fecha a máscara, o segundo fecha o nó com o conteúdo.
    let masked_body = |snapshot: &gtk::Snapshot| {
        snapshot.push_mask(gsk::MaskMode::Alpha);
        snapshot.append_color(&black, &rect(n - 0.5, n - 0.5, w - 2.0 * n + 1.0, h - 2.0 * n + 1.0)); // 0,5 px de sobreposição: sem emendas
        // faixas de máscara um pouco maiores no sentido do comprimento (cobrem a emenda com os cantos)
        let band_mask = |i: usize| -> gtk::graphene::Rect {
            match i { 0 => rect(n - 0.5, 0.0, w - 2.0 * n + 1.0, n), 1 => rect(n - 0.5, h - n, w - 2.0 * n + 1.0, n), 2 => rect(0.0, n - 0.5, n, h - 2.0 * n + 1.0), _ => rect(w - n, n - 0.5, n, h - 2.0 * n + 1.0) }
        };
        for i in 0..4 {
            match t.edges[i].as_ref().and_then(|p| p.mask.as_ref()) {
                Some(m) => tex_at(snapshot, m, band_mask(i)),
                None => snapshot.append_color(&black, &band_mask(i)),
            }
        }
        for i in 0..4 {
            match t.corners[i].as_ref().and_then(|p| p.mask.as_ref()) {
                Some(m) => tex_at(snapshot, m, corner_rect(i)),
                None => snapshot.append_color(&black, &corner_rect(i)),
            }
        }
        snapshot.pop();
        body(snapshot);
        snapshot.pop();
    };

    // contorno das peças por cima
    let outline = |snapshot: &gtk::Snapshot| {
        for i in 0..4 {
            if let Some(d) = t.edges[i].as_ref().and_then(|p| p.draw.as_ref()) { tex_at(snapshot, d, band(i)); }
            if let Some(d) = t.corners[i].as_ref().and_then(|p| p.draw.as_ref()) { tex_at(snapshot, d, corner_rect(i)); }
        }
    };

    if blend == gsk::BlendMode::Default {
        fx(snapshot);
        masked_body(snapshot);
        outline(snapshot);
    } else {
        // push_blend NÃO é um grupo em volta das peças: ele mistura duas imagens e pede dois pop().
        // Até o primeiro pop() grava a imagem de baixo; depois, a de cima, até o segundo pop().
        // A de baixo é a área já desenhada (fundo + conteúdo recortados) e a de cima são as peças do
        // SVG (efeitos + contorno): onde a peça é transparente a área fica intacta, e os efeitos fora
        // da caixa, onde embaixo é transparente, aparecem como são. Envolver só as peças com um pop()
        // deixava o nó aberto: o resto da janela entrava como imagem de cima (área transparente,
        // piscando no hover) e o GTK reclamava de push/pop demais.
        snapshot.push_blend(blend);
        masked_body(snapshot);
        snapshot.pop();
        fx(snapshot);
        outline(snapshot);
        snapshot.pop();
    }
}

// Miniaturas do mosaico: recorta cada miniatura com a forma do preset da área "mosaic" (ou o arredondado padrão).
pub fn with_tile_shape(s: &gtk::Snapshot, r: &gtk::graphene::Rect, scale: i32, draw: impl Fn(&gtk::Snapshot)) {
    let preset = TILE_PRESET.with(|p| p.borrow().clone());
    if let Some(p) = preset.filter(|p| p.has_shape()) {
        // o preset é reduzido para caber na miniatura (zoom em passos de 5% para reaproveitar texturas)
        if let Some(base) = p.textures(scale, 1.0).filter(|b| b.n > 0.0) {
            let zoom = ((r.width().min(r.height()) * 0.42 / base.n).min(1.0) / 0.05).floor() * 0.05;
            if zoom >= 0.15 {
                if let Some(t) = p.textures(scale, zoom as f32) {
                    s.save();
                    s.translate(&r.top_left());
                    let blend = TILE_BLEND.with(|b| blend_mode(&b.borrow()));
                    paint_shaped(s, &t, r.width(), r.height(), blend, &|s| { s.translate(&gtk::graphene::Point::new(-r.x(), -r.y())); draw(s); });
                    s.restore();
                    return;
                }
            }
        }
    }
    s.push_rounded_clip(&gsk::RoundedRect::from_rect(*r, 3.0));
    draw(s);
    s.pop();
}

glib::wrapper! {
    pub struct ShapedBin(ObjectSubclass<imp::ShapedBin>) @extends gtk::Widget;
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ShapedBin {
        pub bg: RefCell<Option<gtk::Widget>>,
        pub child: RefCell<Option<gtk::Widget>>,
        pub preset: RefCell<Option<Rc<Preset>>>,
        pub zoom_pct: std::cell::Cell<i32>, // 0 = 100%
        pub sel_only: std::cell::Cell<bool>, // só desenha a forma quando selecionado (área "selection")
        pub selected: std::cell::Cell<bool>,
        pub blend: RefCell<String>, // modo de mesclagem das peças (id de BLEND_MODES)
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ShapedBin {
        const NAME: &'static str = "GavetaShapedBin";
        type Type = super::ShapedBin;
        type ParentType = gtk::Widget;
        fn class_init(klass: &mut Self::Class) { klass.set_css_name("shapedbin"); }
    }

    impl ObjectImpl for ShapedBin {
        fn dispose(&self) {
            if let Some(c) = self.child.take() { c.unparent(); }
            if let Some(b) = self.bg.take() { b.unparent(); }
        }
    }

    impl ShapedBin {
        pub fn zoom(&self) -> f32 { if self.zoom_pct.get() == 0 { 1.0 } else { self.zoom_pct.get() as f32 / 100.0 } }

        // a forma está ativa agora? (no modo "só selecionado", apenas com o item selecionado)
        pub fn active(&self) -> bool { !self.sel_only.get() || self.selected.get() }

        pub fn margins(&self) -> [i32; 4] {
            if self.sel_only.get() { return [0; 4]; } // o realce não desloca o conteúdo
            let z = self.zoom();
            self.preset.borrow().as_ref().filter(|p| p.has_shape()).map_or([0; 4], |p| p.margins.map(|m| (m as f32 * z).round() as i32))
        }
    }

    impl WidgetImpl for ShapedBin {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.child.borrow().clone() else { return (0, 0, -1, -1) };
            let [ml, mt, mr, mb] = self.margins();
            if orientation == gtk::Orientation::Horizontal {
                let (min, nat, _, _) = child.measure(orientation, if for_size >= 0 { (for_size - mt - mb).max(0) } else { -1 });
                (min + ml + mr, nat + ml + mr, -1, -1)
            } else {
                let (min, nat, _, _) = child.measure(orientation, if for_size >= 0 { (for_size - ml - mr).max(0) } else { -1 });
                (min + mt + mb, nat + mt + mb, -1, -1)
            }
        }

        fn size_allocate(&self, w: i32, h: i32, _baseline: i32) {
            let [ml, mt, mr, mb] = self.margins();
            if let Some(bg) = self.bg.borrow().as_ref() { bg.size_allocate(&gtk::Allocation::new(0, 0, w, h), -1); }
            if let Some(c) = self.child.borrow().as_ref() {
                c.size_allocate(&gtk::Allocation::new(ml, mt, (w - ml - mr).max(0), (h - mt - mb).max(0)), -1);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (Some(child), bg) = (self.child.borrow().clone(), self.bg.borrow().clone()) else { return };
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            let tex = if self.active() { self.preset.borrow().as_ref().and_then(|p| p.textures(obj.scale_factor(), self.zoom())) } else { None };
            let Some(t) = tex.filter(|t| w >= 2.0 * t.n && h >= 2.0 * t.n && t.n > 0.0) else {
                obj.snapshot_child(&child, snapshot); // sem forma: o CSS do filho desenha tudo
                return;
            };
            paint_shaped(snapshot, &t, w, h, blend_mode(&self.blend.borrow()), &|s| {
                if let Some(bg) = &bg { obj.snapshot_child(bg, s); }
                obj.snapshot_child(&child, s);
            });
        }
    }
}

impl ShapedBin {
    // `area`: identificador usado nas preferências ("" para usos soltos, como os ícones de amostra).
    pub fn new(child: &impl IsA<gtk::Widget>, area: &str) -> Self {
        let obj: Self = glib::Object::new();
        let imp = obj.imp();
        // camada de fundo com as mesmas classes CSS do filho, para pintar também a parte que fica fora dele (os lobos)
        let bg = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bg.set_css_classes(&child.css_classes().iter().map(|s| s.as_str()).collect::<Vec<_>>());
        bg.add_css_class("gv-bg");
        bg.set_can_target(false);
        bg.set_visible(false);
        bg.set_parent(&obj);
        child.as_ref().set_parent(&obj);
        imp.bg.replace(Some(bg.upcast()));
        imp.child.replace(Some(child.as_ref().clone().upcast()));
        // o filho é quem decide a expansão
        obj.set_hexpand(child.as_ref().hexpands());
        obj.set_vexpand(child.as_ref().vexpands());
        obj.set_halign(child.as_ref().halign());
        obj.set_valign(child.as_ref().valign());
        obj.imp().sel_only.set(area == "selection");
        if !area.is_empty() {
            AREAS.with(|a| a.borrow_mut().push((area.to_string(), obj.downgrade())));
            // criado depois do último apply_all (ex.: célula nova da grade): já nasce com o preset da área
            if let Some(p) = LAST_CFG.with(|c| c.borrow().as_ref().and_then(|c| resolve(c, area))) { obj.set_preset(Some(p)); }
            if let Some(b) = LAST_CFG.with(|c| c.borrow().as_ref().map(|c| resolve_blend(c, area))) { obj.set_blend(&b); }
        }
        obj
    }

    // Reduz/amplia o desenho do preset (usado nas amostras dos seletores).
    pub fn set_zoom(&self, z: f32) {
        self.imp().zoom_pct.set((z * 100.0).round() as i32);
        self.queue_resize();
    }

    // O widget envolvido (a célula, o painel...).
    pub fn content(&self) -> Option<gtk::Widget> { self.imp().child.borrow().clone() }

    // Realce de item selecionado: a camada de fundo ganha a cor de seleção.
    pub fn set_selected(&self, on: bool) {
        self.imp().selected.set(on);
        self.queue_draw();
        if let Some(bg) = self.imp().bg.borrow().as_ref() { if on { bg.add_css_class("gv-sel-on"); } else { bg.remove_css_class("gv-sel-on"); } }
    }

    // Classes CSS da camada de fundo (por padrão, as do filho).
    pub fn set_bg_classes(&self, classes: &[&str]) {
        if let Some(bg) = self.imp().bg.borrow().as_ref() { bg.set_css_classes(classes); bg.add_css_class("gv-bg"); }
    }

    // Modo de mesclagem das peças do canto sobre o fundo da área.
    pub fn set_blend(&self, id: &str) {
        if *self.imp().blend.borrow() != id {
            *self.imp().blend.borrow_mut() = id.to_string();
            self.queue_draw();
        }
    }

    pub fn set_preset(&self, p: Option<Rc<Preset>>) {
        let imp = self.imp();
        let shaped = p.as_ref().map_or(false, |p| p.has_shape());
        let flat = p.is_some();
        imp.preset.replace(p);
        if let Some(bg) = imp.bg.borrow().as_ref() { bg.set_visible(shaped); }
        if let Some(c) = imp.child.borrow().as_ref() {
            // com forma própria o CSS não arredonda: o recorte é feito pela máscara
            if flat { c.add_css_class("gv-flat"); } else { c.remove_css_class("gv-flat"); }
        }
        if let Some(bg) = imp.bg.borrow().as_ref() { if flat { bg.add_css_class("gv-flat"); } else { bg.remove_css_class("gv-flat"); } }
        self.queue_resize();
        self.queue_draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_modes_map_to_gsk() {
        assert_eq!(blend_mode("normal"), gsk::BlendMode::Default);
        assert_eq!(blend_mode("multiply"), gsk::BlendMode::Multiply);
        assert_eq!(blend_mode("screen"), gsk::BlendMode::Screen);
        assert_eq!(blend_mode("overlay"), gsk::BlendMode::Overlay);
        assert_eq!(blend_mode("desconhecido"), gsk::BlendMode::Default);
        // todo modo da lista tem tradução e um BlendMode próprio (menos o normal)
        for (id, key) in BLEND_MODES {
            assert!(key.starts_with("blend_"), "{id}");
            if id != "normal" { assert_ne!(blend_mode(id), gsk::BlendMode::Default, "{id}"); }
        }
    }
}
