// Miniaturas no padrão freedesktop: cache em ~/.cache/thumbnails/{normal,large}, thumbnailers externos
// (.thumbnailer) para o que não é imagem, e marcador de falha para não repetir o que não funciona.
use gtk::{gdk_pixbuf::Pixbuf, gio, glib, prelude::*};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug)]
struct Entry {
    exec: String,
    mime_types: Vec<String>,
}

// Tempo máximo de um thumbnailer externo (vídeo grande em HD lento passa fácil de 2,5 s).
const EXTERNAL_TIMEOUT: Duration = Duration::from_secs(12);

fn which_bin(name: &str) -> bool {
    if name.contains('/') {
        return Path::new(name).is_file();
    }
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|d| d.join(name).is_file())
    })
}

fn thumbnailer_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        glib::user_data_dir().join("thumbnailers"),
        PathBuf::from("/usr/local/share/thumbnailers"),
        PathBuf::from("/usr/share/thumbnailers"),
    ];
    if let Some(xdg) = std::env::var_os("XDG_DATA_DIRS") {
        for base in std::env::split_paths(&xdg) {
            dirs.push(base.join("thumbnailers"));
        }
    }
    let mut seen = Vec::new();
    for d in dirs {
        if d.is_dir() && !seen.contains(&d) {
            seen.push(d);
        }
    }
    seen
}

fn parse_thumbnailer_file(path: &Path) -> Option<Entry> {
    let content = fs::read_to_string(path).ok()?;
    let mut in_section = false;
    let mut try_exec = None::<String>;
    let mut exec = None::<String>;
    let mut mime_types = Vec::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == "[Thumbnailer Entry]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            match key {
                "TryExec" => try_exec = Some(val.to_string()),
                "Exec" => exec = Some(val.to_string()),
                "MimeType" => {
                    for m in val.split(';') {
                        let m = m.trim().to_lowercase();
                        if !m.is_empty() {
                            mime_types.push(m);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let exec = exec?;
    if exec.is_empty() || mime_types.is_empty() {
        return None;
    }
    if let Some(te) = try_exec {
        let first = te.split_whitespace().next().unwrap_or("");
        if !first.is_empty() && !which_bin(first) {
            return None;
        }
    }
    let first_cmd = exec.split_whitespace().next().unwrap_or("");
    let clean_cmd = first_cmd.trim_matches('"');
    if clean_cmd.is_empty() || !which_bin(clean_cmd) {
        return None;
    }

    Some(Entry { exec, mime_types })
}


fn mime_matches(pattern: &str, mime: &str) -> bool {
    if pattern == "*/*" || pattern.eq_ignore_ascii_case(mime) { return true; }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        return mime.split('/').next().map_or(false, |t| t.eq_ignore_ascii_case(prefix));
    }
    gio::content_type_is_a(mime, pattern) // subtipos (ex.: application/x-matroska ⊂ video/x-matroska)
}

// Lê todos os .thumbnailer uma única vez (antes eram relidos a cada tipo novo encontrado).
fn index() -> &'static Vec<Entry> {
    static INDEX: OnceLock<Vec<Entry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut out = vec![];
        for dir in thumbnailer_dirs() {
            let Ok(rd) = fs::read_dir(dir) else { continue };
            let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("thumbnailer")).collect();
            files.sort();
            out.extend(files.iter().filter_map(|p| parse_thumbnailer_file(p)));
        }
        // Sem nenhum .thumbnailer de vídeo instalado, usa ffmpegthumbnailer ou ffmpeg se existirem.
        if which_bin("ffmpegthumbnailer") {
            out.push(Entry { exec: "ffmpegthumbnailer -i %i -o %o -s %s -c png".into(), mime_types: vec!["video/*".into()] });
        } else if which_bin("ffmpeg") {
            out.push(Entry { exec: "ffmpeg -y -loglevel error -ss 1 -i %i -frames:v 1 -vf scale=%s:-1 %o".into(), mime_types: vec!["video/*".into()] });
        }
        out
    })
}

// Thumbnailers vindos de plugins (têm prioridade sobre os do sistema).
static PLUGIN_ENTRIES: std::sync::Mutex<Vec<Entry>> = std::sync::Mutex::new(Vec::new());

pub fn set_plugin_thumbnailers(list: Vec<(Vec<String>, String)>) {
    if let Ok(mut g) = PLUGIN_ENTRIES.lock() {
        *g = list.into_iter().map(|(mime_types, exec)| Entry { exec, mime_types }).collect();
    }
}

fn find_thumbnailer(mime: &str) -> Option<Entry> {
    if let Ok(g) = PLUGIN_ENTRIES.lock() {
        if let Some(e) = g.iter().find(|e| e.mime_types.iter().any(|p| mime_matches(p, mime))) { return Some(e.clone()); }
    }
    index().iter().find(|e| e.mime_types.iter().any(|p| mime_matches(p, mime))).cloned()
}

pub fn has_external(mime: &str) -> bool { find_thumbnailer(mime).is_some() }

// ---------- cache ----------

fn cache_base_dir() -> PathBuf { glib::user_cache_dir().join("thumbnails") }

fn flavor_name(size: i32) -> &'static str { if size <= 128 { "normal" } else { "large" } }

fn hash_of(path: &Path) -> (String, String) {
    let uri = gio::File::for_path(path).uri().to_string();
    let hash = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri).map(|s| s.to_string()).unwrap_or_default();
    (uri, hash)
}

fn mtime_secs(p: &Path) -> i64 {
    fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

// Miniatura já pronta e válida (confere Thumb::MTime gravado no PNG, como manda o padrão).
pub fn cached(path: &Path, size: i32, mtime: i64) -> Option<Pixbuf> {
    let (_, hash) = hash_of(path);
    let png = cache_base_dir().join(flavor_name(size)).join(format!("{hash}.png"));
    let pb = Pixbuf::from_file(&png).ok()?;
    // Prévias de fonte da 1.1.4 podiam sair com fonte substituta (ver font_preview);
    // só aceita cache de fonte gravado já com a marca da geração corrigida.
    if font_ext(path) && pb.option("tEXt::Gaveta::FontPreview").as_deref() != Some("2") { return None; }
    match pb.option("tEXt::Thumb::MTime").and_then(|m| m.parse::<i64>().ok()) {
        Some(m) => (mtime == 0 || m == mtime).then_some(pb),
        None => (mtime == 0 || mtime_secs(&png) >= mtime).then_some(pb), // PNG de outro programa sem a marca
    }
}

pub fn store(path: &Path, pb: &Pixbuf, size: i32, mtime: i64) {
    let dir = cache_base_dir().join(flavor_name(size));
    let _ = fs::create_dir_all(&dir);
    let (uri, hash) = hash_of(path);
    let out = dir.join(format!("{hash}.png"));
    let tmp = dir.join(format!(".{hash}.tmp-{}-{}.png", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let mt = mtime.to_string();
    // compressão 1: o PNG é só cache, gravar rápido importa mais que economizar bytes
    let mut opts: Vec<(&str, &str)> = vec![("tEXt::Thumb::URI", uri.as_str()), ("tEXt::Thumb::MTime", mt.as_str()), ("compression", "1")];
    if font_ext(path) { opts.push(("tEXt::Gaveta::FontPreview", "2")); }
    let ok = pb.savev(&tmp, "png", &opts).is_ok();
    if !(ok && fs::rename(&tmp, &out).is_ok()) { let _ = fs::remove_file(&tmp); }
}

fn fit(pb: Pixbuf, size: i32) -> Pixbuf {
    let (w, h) = (pb.width(), pb.height());
    if w <= size && h <= size { return pb; }
    let s = (size as f64 / w as f64).min(size as f64 / h as f64);
    pb.scale_simple(((w as f64 * s).round() as i32).max(1), ((h as f64 * s).round() as i32).max(1), gtk::gdk_pixbuf::InterpType::Bilinear).unwrap_or(pb)
}

// Imagem comum: usa o cache; senão decodifica já reduzida (JPEG usa escala por DCT, muito mais rápido) e grava.
// GIF animado grande: o carregador comum decodifica TODOS os quadros (centenas de MB de memória e muito tempo).
// Aqui lê só a estrutura do arquivo até o fim do primeiro quadro (cabeçalho, tabela de cores, extensões e o primeiro
// bloco de imagem), fecha com o terminador do GIF e decodifica esse "GIF de um quadro só".
fn gif_first_frame(path: &Path, size: i32) -> Option<Pixbuf> {
    use gtk::gdk_pixbuf::{InterpType, PixbufLoader};
    let bytes = gif_first_frame_bytes(path)?;
    let loader = PixbufLoader::new();
    loader.write(&bytes).ok()?;
    loader.close().ok()?;
    let pb = loader.pixbuf()?;
    let (w, h) = (pb.width(), pb.height());
    if w <= size && h <= size { return pb.copy(); }
    let k = (size as f64 / w as f64).min(size as f64 / h as f64);
    pb.scale_simple(((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1), InterpType::Bilinear)
}

fn gif_first_frame_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    fn take(f: &mut impl Read, n: usize, out: &mut Vec<u8>) -> Option<Vec<u8>> {
        let mut v = vec![0u8; n];
        f.read_exact(&mut v).ok()?;
        out.extend_from_slice(&v);
        Some(v)
    }
    // blocos de dados: [tamanho][dados]... terminando em tamanho 0
    fn sub_blocks(f: &mut impl Read, out: &mut Vec<u8>) -> Option<()> {
        loop {
            let n = take(f, 1, out)?[0] as usize;
            if n == 0 { return Some(()); }
            take(f, n, out)?;
        }
    }
    let mut f = std::io::BufReader::new(fs::File::open(path).ok()?);
    let mut out = Vec::new();
    let hdr = take(&mut f, 13, &mut out)?;
    if &hdr[0..3] != b"GIF" { return None; }
    if hdr[10] & 0x80 != 0 { take(&mut f, 3usize << ((hdr[10] & 7) + 1), &mut out)?; }
    loop {
        match take(&mut f, 1, &mut out)?[0] {
            0x21 => { take(&mut f, 1, &mut out)?; sub_blocks(&mut f, &mut out)?; } // extensão (controle, laço, comentário)
            0x2C => {
                let d = take(&mut f, 9, &mut out)?;
                if d[8] & 0x80 != 0 { take(&mut f, 3usize << ((d[8] & 7) + 1), &mut out)?; }
                take(&mut f, 1, &mut out)?; // tamanho mínimo do código LZW
                sub_blocks(&mut f, &mut out)?;
                out.push(0x3B);
                return Some(out);
            }
            0x3B => return Some(out),
            _ => return None,
        }
    }
}

pub fn decode_native(path: &Path, size: i32, mtime: i64) -> Option<Pixbuf> {
    if let Some(pb) = cached(path, size, mtime) { return Some(pb); }
    let (w, h) = Pixbuf::file_info(path).map(|(_, w, h)| (w, h)).unwrap_or((0, 0));
    let is_gif = path.extension().and_then(|e| e.to_str()).map_or(false, |e| e.eq_ignore_ascii_case("gif"));
    let pb = match is_gif.then(|| gif_first_frame(path, size)).flatten() {
        Some(pb) => pb,
        None => Pixbuf::from_file_at_scale(path, size, size, true).ok()?,
    };
    // imagens pequenas não precisam de cópia em cache
    if w > size || h > size { store(path, &pb, size, mtime); }
    Some(pb)
}

// ---------- falhas ----------

fn fail_marker(path: &Path) -> PathBuf {
    let (_, hash) = hash_of(path);
    cache_base_dir().join("fail").join("gaveta").join(format!("{hash}.png"))
}

pub fn recently_failed(path: &Path, mtime: i64) -> bool {
    let m = fail_marker(path);
    // Marcadores antigos (vazios) são ignorados uma vez: falha de thumbnailer externo
    // anterior à geração própria de fontes/AppImage/exe não pode bloquear a nova.
    mtime_secs(&m) >= mtime && fs::read(&m).map_or(false, |c| c == b"gaveta2")
}

fn mark_failed(path: &Path) {
    let m = fail_marker(path);
    if let Some(d) = m.parent() { let _ = fs::create_dir_all(d); }
    let _ = fs::write(m, b"gaveta2");
}

// ---------- thumbnailer externo ----------

fn expand_exec(template: &str, input_path: &Path, output_path: &Path, size: i32) -> Vec<String> {
    let uri = gio::File::for_path(input_path).uri();
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = None::<char>;

    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = in_quotes {
            if c == q {
                in_quotes = None;
            } else {
                cur.push(c);
            }
            continue;
        }
        if c == '"' || c == '\'' {
            in_quotes = Some(c);
            continue;
        }
        if c.is_whitespace() {
            if !cur.is_empty() {
                args.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if c == '%' {
            match chars.next() {
                Some('u') => cur.push_str(&uri),
                Some('f') | Some('i') => cur.push_str(&input_path.to_string_lossy()),
                Some('s') => cur.push_str(&size.to_string()),
                Some('o') => cur.push_str(&output_path.to_string_lossy()),
                Some('%') => cur.push('%'),
                Some(other) => {
                    cur.push('%');
                    cur.push(other);
                }
                None => cur.push('%'),
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}


// Roda o thumbnailer externo (processo próprio, prioridade baixa, com tempo limite) e guarda no cache.
pub fn generate_external(path: &Path, mime: &str, size: i32, mtime: i64) -> Option<Pixbuf> {
    if let Some(pb) = cached(path, size, mtime) { return Some(pb); }
    if recently_failed(path, mtime) { return None; }
    let entry = find_thumbnailer(mime)?;
    let dir = cache_base_dir().join(flavor_name(size));
    let _ = fs::create_dir_all(&dir);
    let temp_out = dir.join(format!(".thumb-{}-{}.png", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let argv = expand_exec(&entry.exec, path, &temp_out, size);
    let (program, rest) = argv.split_first()?;
    let mut cmd = Command::new(program);
    cmd.args(rest).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe { cmd.pre_exec(|| { libc::nice(10); Ok(()) }); }
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + EXTERNAL_TIMEOUT;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => { let _ = child.kill(); let _ = child.wait(); break false; }
        }
    };
    let pb = if ok { Pixbuf::from_file(&temp_out).ok().map(|pb| fit(pb, size)) } else { None };
    let _ = fs::remove_file(&temp_out);
    match pb {
        Some(pb) => { store(path, &pb, size, mtime); Some(pb) }
        None => { mark_failed(path); None }
    }
}

// ---------- fontes, AppImage e .exe ----------

pub fn font_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map_or(false, |e| {
        matches!(e.to_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc" | "woff" | "woff2" | "pfb" | "pfa" | "bdf" | "pcf" | "snf")
    })
}

pub fn appimage_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map_or(false, |e| e.eq_ignore_ascii_case("appimage"))
}

pub fn exe_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map_or(false, |e| e.eq_ignore_ascii_case("exe"))
}

pub fn ico_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map_or(false, |e| e.eq_ignore_ascii_case("ico"))
}

pub fn special_ext(path: &Path) -> bool { font_ext(path) || appimage_ext(path) || exe_ext(path) || ico_ext(path) }

// Miniatura de fonte/AppImage/.exe, com o mesmo cache freedesktop das imagens.
pub fn decode_special(path: &Path, size: i32, mtime: i64) -> Option<Pixbuf> {
    if let Some(pb) = cached(path, size, mtime) { return Some(pb); }
    if recently_failed(path, mtime) { return None; }
    let pb = if font_ext(path) { font_preview(path, size) }
        else if appimage_ext(path) { appimage_icon(path, size) }
        else if exe_ext(path) { exe_icon(path, size) }
        else if ico_ext(path) { fs::read(path).ok().and_then(|d| ico_pixbuf(&d, size)) }
        else { None };
    match pb {
        Some(pb) => { let pb = fit(pb, size); store(path, &pb, size, mtime); Some(pb) }
        None => { mark_failed(path); None }
    }
}

// pangocairo via FFI (a crate gtk4 não reexporta pangocairo; evita dependência nova)
fn pango_cairo_show(cr: &gtk::cairo::Context, layout: &gtk::pango::Layout) {
    use glib::translate::*;
    #[link(name = "pangocairo-1.0")]
    extern "C" { fn pango_cairo_show_layout(cr: *mut std::ffi::c_void, layout: *mut gtk::pango::ffi::PangoLayout); }
    unsafe { pango_cairo_show_layout(cr.to_raw_none() as *mut std::ffi::c_void, layout.to_glib_none().0); }
}

// Prévia da fonte: "Aa" grande + linha menor, desenhados com a própria fonte.
//
// O arquivo precisa entrar num FcConfig e o layout tem que nascer de um fontmap
// que usa ESSE config: FcInitLoadConfigAndFonts cria um config novo que não vira
// o atual, então um layout comum (fontmap padrão) não enxerga fonte não instalada
// e o Pango substitui por uma padrão qualquer — era o defeito da 1.1.4, em que
// toda fonte baixada gerava a mesma prévia em sans. Família e renderização saem
// do mesmo config aqui, e config/fontmap são destruídos ao fim (antes vazavam).
fn font_preview(path: &Path, size: i32) -> Option<Pixbuf> {
    use gtk::{cairo, pango};
    use glib::translate::*;
    use std::ffi::{c_char, c_void, CString};
    #[link(name = "fontconfig")]
    extern "C" {
        fn FcInitLoadConfigAndFonts() -> *mut c_void;
        fn FcConfigAppFontAddFile(config: *mut c_void, file: *const c_char) -> i32;
        fn FcConfigGetFonts(config: *mut c_void, set: i32) -> *mut c_void;
        fn FcPatternGetString(pattern: *mut c_void, object: *const c_char, n: i32, value: *mut *mut c_char) -> i32;
        fn FcConfigDestroy(config: *mut c_void);
    }
    #[link(name = "pangocairo-1.0")]
    extern "C" { fn pango_cairo_font_map_new() -> *mut c_void; }
    #[link(name = "pangoft2-1.0")]
    extern "C" { fn pango_fc_font_map_set_config(fontmap: *mut c_void, config: *mut c_void); }

    // Dono dos objetos FFI: destrói na ordem inversa ao sair, mesmo em erro.
    struct FontEnv { config: *mut c_void, fontmap: *mut c_void }
    impl Drop for FontEnv {
        fn drop(&mut self) {
            unsafe {
                if !self.fontmap.is_null() { glib::gobject_ffi::g_object_unref(self.fontmap as *mut glib::gobject_ffi::GObject); }
                if !self.config.is_null() { FcConfigDestroy(self.config); }
            }
        }
    }

    let cpath = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let (env, layout, family) = unsafe {
        let config = FcInitLoadConfigAndFonts();
        if config.is_null() { return None; }
        let mut env = FontEnv { config, fontmap: std::ptr::null_mut() };
        if FcConfigAppFontAddFile(config, cpath.as_ptr()) == 0 { return None; }
        // FcSetApplication = 1: só as fontes adicionadas por FcConfigAppFontAddFile
        let set = FcConfigGetFonts(config, 1);
        if set.is_null() { return None; }
        let nfont = *(set as *const i32);
        let fonts = *(set as *const *mut *mut c_void).add(1);
        if nfont <= 0 || fonts.is_null() { return None; }
        let mut value: *mut c_char = std::ptr::null_mut();
        let family_key = CString::new("family").ok()?;
        if FcPatternGetString(*fonts, family_key.as_ptr(), 0, &mut value) != 0 || value.is_null() { return None; }
        let family = std::ffi::CStr::from_ptr(value).to_str().ok()?.to_string();
        env.fontmap = pango_cairo_font_map_new();
        if env.fontmap.is_null() { return None; }
        pango_fc_font_map_set_config(env.fontmap, config);
        let fontmap = pango::FontMap::from_glib_none(env.fontmap as *mut pango::ffi::PangoFontMap);
        let context = fontmap.create_context();
        (env, pango::Layout::new(&context), family)
    };
    let _env = env; // vive até o fim da renderização

    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.paint().ok()?;
        cr.set_source_rgb(0.12, 0.12, 0.14);
        let mut desc = pango::FontDescription::new();
        desc.set_family(&family);
        desc.set_size((size as f64 * 0.44 * pango::SCALE as f64) as i32);
        layout.set_font_description(Some(&desc));
        layout.set_text("Aa");
        let (w, h) = layout.pixel_size();
        cr.move_to((size - w) as f64 / 2.0, size as f64 * 0.08);
        pango_cairo_show(&cr, &layout);
        let mut desc2 = pango::FontDescription::new();
        desc2.set_family(&family);
        desc2.set_size((size as f64 * 0.16 * pango::SCALE as f64) as i32);
        layout.set_font_description(Some(&desc2));
        layout.set_text("Ag 123");
        let (w2, _) = layout.pixel_size();
        cr.move_to((size - w2) as f64 / 2.0, size as f64 * 0.08 + h as f64);
        pango_cairo_show(&cr, &layout);
    }
    surface_to_pixbuf(&mut surface)
}

fn surface_to_pixbuf(surface: &mut gtk::cairo::ImageSurface) -> Option<Pixbuf> {
    let (w, h, stride) = (surface.width(), surface.height(), surface.stride());
    let data = surface.data().ok()?;
    // cairo ARGB32 em little-endian é BGRA em memória; Pixbuf quer RGBA.
    let mut rgba = vec![0u8; (stride * h) as usize];
    for i in 0..(w * h) as usize {
        let s = (i / w as usize) * stride as usize + (i % w as usize) * 4;
        rgba[s] = data[s + 2];
        rgba[s + 1] = data[s + 1];
        rgba[s + 2] = data[s];
        rgba[s + 3] = data[s + 3];
    }
    Some(Pixbuf::from_bytes(&glib::Bytes::from(&rgba), gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, w, h, stride))
}

// Ícone do AppImage: extrai .DirIcon (ou o Icon= do .desktop interno) com 7z/7zz.
// Sem 7z instalado não há miniatura (o AppImage já embute o 7zz só no pacote do Gaveta).
fn appimage_icon(path: &Path, size: i32) -> Option<Pixbuf> {
    let seven = ["7zz", "7z"].into_iter().find(|b| which_bin(b))?;
    let list = Command::new(seven).args(["l", "-slt"]).arg(path).output().ok()?;
    if !list.status.success() { return None; }
    let text = String::from_utf8_lossy(&list.stdout);
    let names: Vec<String> = text.lines().filter_map(|l| l.strip_prefix("Path = ")).map(|s| s.trim().to_string()).collect();
    let mut candidates: Vec<String> = names.iter().filter(|n| n.ends_with(".DirIcon")).cloned().collect();
    // .desktop interno aponta o ícone pelo nome
    if let Some(desk) = names.iter().find(|n| n.ends_with(".desktop") && !n.contains('/')) {
        if let Some(bytes) = seven_extract(seven, path, desk) {
            if let Some(icon) = String::from_utf8_lossy(&bytes).lines()
                .find_map(|l| l.strip_prefix("Icon=").map(|s| s.trim().to_string())) {
                for ext in ["png", "svg", "ico", "xpm"] {
                    let want = format!("{icon}.{ext}");
                    if let Some(n) = names.iter().find(|n| n.ends_with(&want)) { candidates.push(n.clone()); }
                }
                if names.contains(&icon) { candidates.push(icon); }
            }
        }
    }
    candidates.extend(names.iter().filter(|n| {
        let l = n.to_lowercase();
        (l.ends_with(".png") || l.ends_with(".svg")) && !l.contains('/')
    }).cloned());
    for name in candidates {
        if let Some(bytes) = seven_extract(seven, path, &name) {
            if let Some(pb) = pixbuf_from_bytes(&bytes, size) { return Some(pb); }
        }
    }
    None
}

fn seven_extract(seven: &str, archive: &Path, name: &str) -> Option<Vec<u8>> {
    let out = Command::new(seven).args(["e", "-so", "-y"]).arg(archive).arg(name)
        .stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}

fn pixbuf_from_bytes(bytes: &[u8], size: i32) -> Option<Pixbuf> {
    use gtk::gdk_pixbuf::PixbufLoader;
    let loader = PixbufLoader::new();
    loader.set_size(size, size);
    loader.write(bytes).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

// Ícone embutido de .exe: parser PE mínimo da seção .rsrc (RT_GROUP_ICON + RT_ICON),
// montando um .ico em memória para o PixbufLoader. Sem wrestool/icotool externos.
fn exe_icon(path: &Path, size: i32) -> Option<Pixbuf> {
    let data = fs::read(path).ok()?;
    let ico = pe_icon_ico(&data)?;
    pixbuf_from_bytes(&ico, size)
}

fn u16le(d: &[u8], o: usize) -> Option<u16> { d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])) }
fn u32le(d: &[u8], o: usize) -> Option<u32> { d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])) }

// (rva, tamanho, offset no arquivo) das seções do PE
fn pe_sections(d: &[u8]) -> Option<Vec<(u32, u32, u32)>> {
    if d.get(0..2)? != b"MZ" { return None; }
    let pe = u32le(d, 0x3c)? as usize;
    if d.get(pe..pe + 4)? != b"PE\0\0" { return None; }
    let n = u16le(d, pe + 6)? as usize;
    let opt_size = u16le(d, pe + 20)? as usize;
    let table = pe + 24 + opt_size;
    let mut out = vec![];
    for i in 0..n {
        let o = table + i * 40;
        out.push((u32le(d, o + 12)?, u32le(d, o + 16)?, u32le(d, o + 20)?));
    }
    Some(out)
}

fn rva_to_off(sections: &[(u32, u32, u32)], rva: u32) -> Option<usize> {
    sections.iter().find(|(va, sz, _)| rva >= *va && rva < va + sz)
        .map(|(va, _, raw)| (raw + (rva - va)) as usize)
}

// Entradas de um diretório de recursos: (id, offset do alvo relativo à base, é diretório)
fn rsrc_entries(d: &[u8], base: usize, dir_off: usize) -> Vec<(u32, usize, bool)> {
    let mut out = vec![];
    let Some(named) = u16le(d, base + dir_off + 12) else { return out };
    let Some(ids) = u16le(d, base + dir_off + 14) else { return out };
    for i in 0..(named + ids) as usize {
        let o = base + dir_off + 16 + i * 8;
        let (Some(name), Some(target)) = (u32le(d, o), u32le(d, o + 4)) else { continue };
        out.push((name & 0x7fff_ffff, (target & 0x7fff_ffff) as usize, target & 0x8000_0000 != 0));
    }
    out
}

fn pe_icon_ico(d: &[u8]) -> Option<Vec<u8>> {
    let sections = pe_sections(d)?;
    // diretório de dados nº 2 = recursos; fica no cabeçalho opcional (PE32: +96, PE32+: +112)
    let pe = u32le(d, 0x3c)? as usize;
    let magic = u16le(d, pe + 24)?;
    let dd = pe + 24 + if magic == 0x20b { 112 } else { 96 };
    let rsrc_rva = u32le(d, dd + 2 * 8)?;
    if rsrc_rva == 0 { return None; }
    let base = rva_to_off(&sections, rsrc_rva)?;
    // nível 1: tipo (3 = RT_ICON, 14 = RT_GROUP_ICON); nível 2: id; nível 3: idioma -> data entry
    let collect = |want: u32| -> Vec<Vec<u8>> {
        let mut blobs = vec![];
        for (ty, off, is_dir) in rsrc_entries(d, base, 0) {
            if ty != want || !is_dir { continue; }
            for (_, off2, is_dir2) in rsrc_entries(d, base, off) {
                if !is_dir2 { continue; }
                for (_, off3, _) in rsrc_entries(d, base, off2) {
                    let de = base + off3;
                    if let (Some(rva), Some(sz)) = (u32le(d, de), u32le(d, de + 4)) {
                        if let Some(o) = rva_to_off(&sections, rva) {
                            if let Some(b) = d.get(o..o + sz as usize) { blobs.push(b.to_vec()); }
                        }
                    }
                }
            }
        }
        blobs
    };
    let icons = collect(3);
    if icons.is_empty() { return None; }
    // grupo aponta os ids; sem grupo, usa a maior imagem solta como .ico de uma entrada
    let groups = collect(14);
    if let Some(g) = groups.first() {
        // GRPICONDIR: reservado(2) tipo(2) contagem(2), depois entradas de 14 bytes com id no fim
        let count = u16le(g, 4)? as usize;
        let mut ico = Vec::new();
        ico.extend_from_slice(&g[0..6]);
        let mut payload = Vec::new();
        let mut written = 0u16;
        for i in 0..count {
            let e = 6 + i * 14;
            let id = u16le(g, e + 12)? as usize;
            // RT_ICON na ordem dos ids do grupo nem sempre casa; usa a imagem de mesmo índice se existir
            let img = icons.get(i).or_else(|| icons.get(id.saturating_sub(1)))?;
            ico.extend_from_slice(&g[e..e + 12]);
            ico.extend_from_slice(&(img.len() as u32).to_le_bytes());
            ico.extend_from_slice(&((6 + count * 16 + payload.len()) as u32).to_le_bytes());
            payload.extend_from_slice(img);
            written += 1;
        }
        if written == 0 { return None; }
        ico.extend_from_slice(&payload);
        return Some(ico);
    }
    let img = icons.iter().max_by_key(|b| b.len())?;
    let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    ico.extend_from_slice(&(img.len() as u32).to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(img);
    Some(ico)
}


// .ico: o gdk-pixbuf recusa entradas PNG comprimidas; extrai a maior entrada e decodifica direto.
fn ico_pixbuf(d: &[u8], size: i32) -> Option<Pixbuf> {
    if u16le(d, 0)? != 0 || u16le(d, 2)? != 1 { return None; }
    let count = u16le(d, 4)? as usize;
    let mut best: Option<&[u8]> = None;
    for i in 0..count {
        let e = 6 + i * 16;
        let len = u32le(d, e + 8)? as usize;
        let off = u32le(d, e + 12)? as usize;
        if let Some(b) = d.get(off..off + len) {
            if best.map_or(true, |b0| b.len() > b0.len()) { best = Some(b); }
        }
    }
    let img = best?;
    if img.starts_with(b"\x89PNG") { return pixbuf_from_bytes(img, size); }
    // entrada BMP/DIB: monta um .ico de uma entrada e tenta o loader
    pixbuf_from_bytes(d, size)
}

#[cfg(test)]
mod special_tests {
    use super::*;
    #[test]
    fn extensoes() {
        assert!(font_ext(Path::new("a.TTF")) && font_ext(Path::new("a.woff2")));
        assert!(appimage_ext(Path::new("a.AppImage")) && exe_ext(Path::new("a.EXE")));
        assert!(!special_ext(Path::new("a.png")));
    }
    #[test]
    fn pe_sem_icone() {
        assert!(pe_icon_ico(b"MZ").is_none());
        assert!(pe_icon_ico(b"hello world, not a pe file at all......").is_none());
    }
}
