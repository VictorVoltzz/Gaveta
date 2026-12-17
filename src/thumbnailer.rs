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
    let ok = pb.savev(&tmp, "png", &[("tEXt::Thumb::URI", uri.as_str()), ("tEXt::Thumb::MTime", mt.as_str()), ("compression", "1")]).is_ok();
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
    m.exists() && mtime_secs(&m) >= mtime
}

fn mark_failed(path: &Path) {
    let m = fail_marker(path);
    if let Some(d) = m.parent() { let _ = fs::create_dir_all(d); }
    let _ = fs::write(m, b"");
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
