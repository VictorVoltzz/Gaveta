// Compactar e extrair. O padrão é o 7-Zip (7zz, 7z ou 7za) com o progresso que o próprio
// programa imprime. Nas preferências dá para trocar por outra ferramenta (a janela dela) ou por um comando.
use crate::{i18n, settings::Settings};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell, fs, io::Read, path::{Path, PathBuf}, process::{Command, Stdio},
    sync::{atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed}, Arc, Condvar, Mutex},
    rc::Rc, time::Duration,
};
use std::os::unix::process::CommandExt;

struct Tool {
    id: &'static str,
    title: &'static str,
    bins: &'static [&'static str],
    flatpak: Option<&'static str>,
    add: &'static str,
    extract_here: &'static str,
    extract_to: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool { id: "file-roller", title: "File Roller", bins: &["file-roller"], flatpak: Some("org.gnome.FileRoller"),
        add: "file-roller --add %F", extract_here: "file-roller --extract-here %F", extract_to: "file-roller --extract %F" },
    Tool { id: "engrampa", title: "Engrampa", bins: &["engrampa"], flatpak: None,
        add: "engrampa --add %F", extract_here: "engrampa --extract-here %F", extract_to: "engrampa --extract %F" },
    Tool { id: "ark", title: "Ark", bins: &["ark"], flatpak: Some("org.kde.ark"),
        add: "ark --add %F", extract_here: "ark --batch --autosubfolder %F", extract_to: "ark --extract %F" },
    Tool { id: "peazip", title: "PeaZip", bins: &["peazip"], flatpak: Some("io.github.peazip.PeaZip"),
        add: "peazip -add2archive %F", extract_here: "peazip -ext2here %F", extract_to: "peazip -ext2folder %F" },
    Tool { id: "xarchiver", title: "Xarchiver", bins: &["xarchiver"], flatpak: None,
        add: "xarchiver --add %F", extract_here: "xarchiver --extract-to %P %F", extract_to: "xarchiver --extract %F" },
    Tool { id: "unfold", title: "Unfold", bins: &["unfold"], flatpak: None,
        add: "unfold --compress %F", extract_here: "unfold --extract-here %F", extract_to: "unfold --extract %F" },
    Tool { id: "winrar", title: "WinRAR", bins: &["winrar", "rar"], flatpak: None,
        add: "winrar a %A %F", extract_here: "winrar x %F %P/", extract_to: "winrar x %F %D/" },
];

const FORMATS: &[(&str, &str)] = &[
    ("7z", "7z"), ("zip", "zip"), ("tar", "tar"), ("tar.gz", "tar.gz"), ("tar.xz", "tar.xz"), ("tar.bz2", "tar.bz2"),
];
const LEVELS: &[(u32, &str)] = &[(0, "arc_level_0"), (1, "arc_level_1"), (5, "arc_level_5"), (9, "arc_level_9")];
const ARCHIVE_EXT: &[&str] = &[
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".txz",
    ".7z", ".zip", ".rar", ".tar", ".gz", ".bz2", ".xz", ".cab", ".iso", ".lzma", ".zst", ".arj", ".lzh",
];

// Pedido de senha da thread de extração para a interface (a senha nunca vai para log nem config).
struct PwAsk { archive: String, wrong: bool }

struct Job {
    pct: AtomicU64,
    pulse: AtomicBool,
    done: AtomicBool,
    cancel: AtomicBool,
    pid: AtomicU32,
    error: Mutex<Option<String>>,
    status: Mutex<String>,
    created: Mutex<Vec<PathBuf>>,
    pw_ask: Mutex<Option<PwAsk>>,
    pw_answer: Mutex<Option<Option<String>>>,
    pw_cv: Condvar,
}

impl Job {
    fn new(status: String, pulse: bool) -> Arc<Self> {
        Arc::new(Self {
            pct: AtomicU64::new(0), pulse: AtomicBool::new(pulse), done: AtomicBool::new(false),
            cancel: AtomicBool::new(false), pid: AtomicU32::new(0), error: Mutex::new(None),
            status: Mutex::new(status), created: Mutex::new(vec![]),
            pw_ask: Mutex::new(None), pw_answer: Mutex::new(None), pw_cv: Condvar::new(),
        })
    }

    // Bloqueia a thread de extração até a interface responder (None = usuário cancelou).
    fn ask_password(&self, archive: &str, wrong: bool) -> Option<String> {
        *self.pw_answer.lock().unwrap() = None;
        *self.pw_ask.lock().unwrap() = Some(PwAsk { archive: archive.to_string(), wrong });
        let mut ans = self.pw_answer.lock().unwrap();
        while ans.is_none() && !self.cancel.load(Relaxed) {
            ans = self.pw_cv.wait(ans).unwrap();
        }
        ans.take().flatten()
    }

    fn answer_password(&self, pw: Option<String>) {
        *self.pw_answer.lock().unwrap() = Some(pw);
        *self.pw_ask.lock().unwrap() = None;
        self.pw_cv.notify_all();
    }
}

fn which(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(name).is_file()))
}

fn flatpak_installed(id: &str) -> bool {
    [glib::home_dir().join(".local/share/flatpak/app").join(id), PathBuf::from("/var/lib/flatpak/app").join(id)]
        .iter().any(|p| p.is_dir())
}

pub fn seven_zip() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for name in ["7zz", "7z", "7za"] {
        if let Some(dir) = std::env::split_paths(&path).find(|d| d.join(name).is_file()) {
            return Some(dir.join(name));
        }
    }
    None
}

fn tool_available(id: &str) -> bool {
    match id {
        "gaveta" => seven_zip().is_some(),
        "custom" => true,
        _ => TOOLS.iter().find(|t| t.id == id).is_some_and(|t| {
            t.bins.iter().any(|b| which(b)) || t.flatpak.is_some_and(|id| flatpak_installed(id))
        }),
    }
}

pub fn is_archive(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    ARCHIVE_EXT.iter().any(|e| name.ends_with(e))
}

fn info_path(f: &gio::FileInfo) -> Option<PathBuf> {
    f.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|g| g.path())
}

pub fn info_is_archive(f: &gio::FileInfo) -> bool {
    f.file_type() != gio::FileType::Directory && info_path(f).is_some_and(|p| is_archive(&p))
}

fn alert(parent: &gtk::Window, message: &str, detail: &str) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .title(message)
        .default_width(420)
        .resizable(true)
        .build();
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16)
        .build();
    let title = gtk::Label::builder().label(message).xalign(0.0).wrap(true).build();
    title.add_css_class("heading");
    root.append(&title);
    if !detail.is_empty() {
        let det = gtk::Label::builder().label(detail).xalign(0.0).wrap(true).selectable(true).build();
        root.append(&det);
    }
    let ok = gtk::Button::with_label(&i18n::tr("close"));
    ok.set_halign(gtk::Align::End);
    {
        let w = win.clone();
        ok.connect_clicked(move |_| w.close());
    }
    root.append(&ok);
    win.set_child(Some(&root));
    win.present();
}

fn sq(p: &Path) -> String { glib::shell_quote(p).to_string_lossy().into_owned() }

fn subst(tmpl: &str, files: &[PathBuf], archive: &Path, dest: &Path) -> String {
    let parent = files.first().and_then(|p| p.parent()).unwrap_or(dest);
    let qf = files.iter().map(|p| sq(p)).collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut it = tmpl.chars();
    while let Some(c) = it.next() {
        if c != '%' { out.push(c); continue; }
        match it.next() {
            Some('F') => out += &qf,
            Some('A') => out += &sq(archive),
            Some('P') => out += &sq(parent),
            Some('N') => {
                let name = archive.file_name().unwrap_or(std::ffi::OsStr::new(""));
                out += &sq(Path::new(name));
            }
            Some('D') => out += &sq(dest),
            Some('%') => out.push('%'),
            Some(o) => { out.push('%'); out.push(o); }
            None => out.push('%'),
        }
    }
    out
}

fn launch_line(id: &str, template: &str) -> Option<String> {
    if id == "custom" { return Some(template.to_string()); }
    if id == "winrar" {
        if which("winrar") { return Some(template.to_string()); }
        if which("rar") { return Some(template.replacen("winrar", "rar", 1)); }
    }
    let tool = TOOLS.iter().find(|t| t.id == id)?;
    let bin = tool.bins.first().copied().unwrap_or("");
    if which(bin) || tool.bins.iter().any(|b| which(b)) { return Some(template.to_string()); }
    let app = tool.flatpak.filter(|i| flatpak_installed(i))?;
    let args = template.split_once(' ').map(|(_, a)| a).unwrap_or("");
    Some(format!("flatpak run --file-forwarding {app} @@ {args} @@"))
}

fn common_parent(paths: &[PathBuf]) -> PathBuf {
    let comps: Vec<Vec<_>> = paths.iter().filter_map(|p| p.parent().map(|d| d.components().map(|c| c.as_os_str().to_os_string()).collect::<Vec<_>>())).collect();
    if comps.is_empty() { return PathBuf::from("."); }
    let mut n = comps.iter().map(|c| c.len()).min().unwrap_or(0);
    for i in 0..n {
        if comps.iter().any(|c| c[i] != comps[0][i]) { n = i; break; }
    }
    let mut out = PathBuf::new();
    for c in &comps[0][..n] { out.push(c); }
    if out.as_os_str().is_empty() { PathBuf::from("/") } else { out }
}

fn stem_of(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    for ext in ARCHIVE_EXT {
        if lower.ends_with(ext) { return name[..name.len() - ext.len()].to_string(); }
    }
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| i18n::tr("arc_default_name"))
}

fn suggest(paths: &[PathBuf]) -> String {
    if paths.len() == 1 { return stem_of(&paths[0]); }
    paths.first().and_then(|p| p.parent()).and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty()).unwrap_or_else(|| i18n::tr("arc_default_name"))
}

fn final_name(base: &str, ext: &str) -> String {
    let base = base.trim();
    if base.to_lowercase().ends_with(&format!(".{ext}")) { base.to_string() } else { format!("{base}.{ext}") }
}

fn bad_name(name: &str) -> bool {
    let name = name.trim();
    name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\')
}

fn inside_sources(dest: &Path, sources: &[PathBuf]) -> bool {
    sources.iter().any(|s| s.is_dir() && dest.starts_with(s))
}

fn percent_of(line: &str) -> Option<u64> {
    let line = line.trim();
    let i = line.find('%')?;
    let start = line[..i].rfind(|c: char| !c.is_ascii_digit()).map(|p| p + 1).unwrap_or(0);
    if start == i { return None; }
    line[start..i].parse().ok()
}

fn clean_log(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch == '\u{8}' { out.pop(); } else if ch != '\r' { out.push(ch); }
    }
    let t = out.trim();
    let n = t.chars().count();
    if n > 800 { t.chars().skip(n - 800).collect() } else { t.to_string() }
}

fn kill_group(pid: u32) {
    if pid == 0 { return; }
    unsafe { libc::kill(-(pid as i32), libc::SIGTERM); }
    std::thread::sleep(Duration::from_millis(250));
    unsafe { libc::kill(-(pid as i32), libc::SIGKILL); }
}

fn pump(mut stdout: impl Read, job: &Job, phase: u64, phases: u64) {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if job.cancel.load(Relaxed) { break; }
        match stdout.read(&mut byte) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        match byte[0] {
            b'\r' | b'\n' => {
                if let Ok(s) = std::str::from_utf8(&line) {
                    if let Some(p) = percent_of(s) {
                        job.pct.store((phase.saturating_mul(100) + p.min(100)) / phases.max(1), Relaxed);
                    }
                }
                line.clear();
            }
            0x08 => { line.pop(); }
            b => line.push(b),
        }
    }
}

fn run_7z(bin: &Path, cwd: &Path, args: &[String], job: &Job, phase: u64, phases: u64) -> Result<(), String> {
    run_7z_pw(bin, cwd, args, job, phase, phases, None)
}

fn run_7z_pw(bin: &Path, cwd: &Path, args: &[String], job: &Job, phase: u64, phases: u64, password: Option<&str>) -> Result<(), String> {
    if job.cancel.load(Relaxed) { return Ok(()); }
    let mut cmd = Command::new(bin);
    cmd.process_group(0).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(pw) = password { cmd.arg(format!("-p{pw}")); }
    cmd.args(args);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    job.pid.store(pid, Relaxed);
    let stderr = child.stderr.take();
    let err_txt = Arc::new(Mutex::new(String::new()));
    let err_c = err_txt.clone();
    let err_thread = std::thread::spawn(move || {
        if let Some(mut e) = stderr {
            let mut s = String::new();
            let _ = e.read_to_string(&mut s);
            *err_c.lock().unwrap() = s;
        }
    });
    if let Some(out) = child.stdout.take() { pump(out, job, phase, phases); }
    if job.cancel.load(Relaxed) { kill_group(pid); }
    let status = child.wait().map_err(|e| e.to_string())?;
    job.pid.store(0, Relaxed);
    let _ = err_thread.join();
    if job.cancel.load(Relaxed) { return Ok(()); }
    if status.success() { Ok(()) } else {
        let log = clean_log(&err_txt.lock().unwrap());
        Err(if log.is_empty() { status.to_string() } else { log })
    }
}

fn list_file(cwd: &Path, paths: &[PathBuf]) -> Result<(PathBuf, PathBuf), String> {
    let mut body = String::new();
    for p in paths {
        let mut rel = p.strip_prefix(cwd).unwrap_or(p.as_path()).to_path_buf();
        if rel.as_os_str().is_empty() { continue; }
        let text = rel.to_string_lossy().into_owned();
        if text.contains('\n') { return Err(i18n::trf("path_error", &[("path", &text), ("error", &i18n::tr("arc_bad_name"))])); }
        if text.starts_with('-') { rel = Path::new(".").join(rel); }
        body.push_str(&rel.to_string_lossy());
        body.push('\n');
    }
    let file = std::env::temp_dir().join(format!("gaveta-list-{}-{}.txt", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    fs::write(&file, body).map_err(|e| e.to_string())?;
    Ok((file, cwd.to_path_buf()))
}

fn seven_args(kind: &str, level: u32, dest: &Path, list: &Path) -> Vec<String> {
    let type_flag = match kind {
        "zip" => "zip",
        "tar" => "tar",
        _ => "7z",
    };
    vec![
        "a".into(), "-sccUTF-8".into(), "-bsp1".into(), "-bso0".into(), "-bse2".into(), "-bb0".into(), "-y".into(),
        format!("-mx={level}"), format!("-t{type_flag}"), dest.display().to_string(), format!("@{}", list.display()),
    ]
}

fn compress_with_7z(bin: &Path, sources: &[PathBuf], dest: &Path, kind: &str, level: u32, job: &Job) -> Result<(), String> {
    let cwd = common_parent(sources);
    let (list, _) = list_file(&cwd, sources)?;
    let result = (|| {
        if matches!(kind, "tar.gz" | "tar.xz" | "tar.bz2") {
            let fname = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into());
            let tmp_name = format!(".{fname}.tar");
            let tmp = dest.parent().unwrap_or(&cwd).join(tmp_name);
            let r = run_7z(bin, &cwd, &seven_args("tar", 0, &tmp, &list), job, 0, 2);
            if r.is_err() || job.cancel.load(Relaxed) { let _ = fs::remove_file(&tmp); return r; }
            let flag = match kind { "tar.xz" => "-txz", "tar.bz2" => "-tbzip2", _ => "-tgzip" };
            let args = vec![
                "a".into(), "-sccUTF-8".into(), "-bsp1".into(), "-bso0".into(), "-bse2".into(), "-bb0".into(), "-y".into(),
                format!("-mx={level}"), flag.into(), dest.display().to_string(), tmp.display().to_string(),
            ];
            let r2 = run_7z(bin, dest.parent().unwrap_or(&cwd), &args, job, 1, 2);
            let _ = fs::remove_file(&tmp);
            r2
        } else {
            run_7z(bin, &cwd, &seven_args(kind, level, dest, &list), job, 0, 1)
        }
    })();
    let _ = fs::remove_file(&list);
    if job.cancel.load(Relaxed) { let _ = fs::remove_file(dest); }
    result
}

// O erro do 7z é de senha? (zip/7z/rar protegidos, cabeçalho cifrado ou senha errada)
fn password_error(log: &str) -> bool {
    let l = log.to_lowercase();
    l.contains("wrong password") || l.contains("password is incorrect")
        || l.contains("cannot open encrypted") || l.contains("enter password")
        || (l.contains("encrypted") && l.contains("password"))
}

// Listagem técnica do 7z (`l -slt`): algum item cifrado? Devolve também os nomes de topo,
// usados para limpar extração parcial de tentativa com senha errada.
fn probe_archive(bin: &Path, cwd: &Path, archive: &Path) -> (bool, Vec<String>) {
    let out = Command::new(bin).current_dir(cwd).stdin(Stdio::null())
        .args(["l", "-slt", "-sccUTF-8", "-bso1", "-bse2", "-bb0", "-y", "-p"])
        .arg(archive).output();
    let Ok(out) = out else { return (false, vec![]) };
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    parse_probe(&text, &err)
}

fn parse_probe(text: &str, err: &str) -> (bool, Vec<String>) {
    let mut encrypted = password_error(err) || password_error(text);
    let mut tops: Vec<String> = vec![];
    let mut first_path = true;
    for line in text.lines() {
        let line = line.trim();
        if line == "Encrypted = +" { encrypted = true; }
        if let Some(path) = line.strip_prefix("Path = ") {
            // a primeira ocorrência é o próprio arquivo (caminho absoluto: o topo seria
            // vazio e ele nem entrava na lista, então remover o primeiro item da lista
            // descartava o primeiro item de verdade); as seguintes são os itens
            if first_path { first_path = false; continue; }
            // itens podem vir como "./arquivo" ou "/arquivo": o topo real é o primeiro
            // componente que não é vazio nem "." nem ".." (senão o parcial não é limpo)
            let Some(top) = path.split(['/', '\\']).find(|c| !matches!(*c, "" | "." | "..")) else { continue };
            let top = top.to_string();
            if !tops.contains(&top) { tops.push(top); }
        }
    }
    (encrypted, tops)
}

fn top_names(dest: &Path) -> Vec<String> {
    fs::read_dir(dest).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

// Apaga o que uma tentativa com senha errada criou no destino (só nomes novos vindos do arquivo;
// sem listagem — cabeçalho cifrado — apaga os nomes novos, que só podem ser da tentativa).
// O nome novo é parcial da tentativa? Com listagem, só o próprio item de topo ou a
// renomeação do `-aou` (nome_1.ext, nome_2.ext...): um "a_backup.txt" alheio ao lado
// de um "a.txt" do arquivo não pode ser apagado. Sem listagem (cabeçalho cifrado),
// qualquer nome novo é da tentativa — quem chama protege o que já existia antes dela.
fn partial_name(name: &str, tops: &[String]) -> bool {
    if tops.is_empty() { return true; }
    tops.iter().any(|t| {
        if name == t { return true; }
        let (stem, ext) = match t.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, Some(e)),
            _ => (t.as_str(), None),
        };
        let Some(rest) = name.strip_prefix(stem).and_then(|r| r.strip_prefix('_')) else { return false };
        let digits = match ext {
            Some(e) => match rest.strip_suffix(e).and_then(|r| r.strip_suffix('.')) {
                Some(d) => d,
                None => return false,
            },
            None => rest,
        };
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn clean_partial(dest: &Path, before: &[String], tops: &[String]) {
    for name in top_names(dest) {
        if before.contains(&name) { continue; }
        if !partial_name(&name, tops) { continue; }
        let p = dest.join(&name);
        if p.is_dir() && !p.is_symlink() { let _ = fs::remove_dir_all(&p); } else { let _ = fs::remove_file(&p); }
    }
}

fn extract_with_7z(bin: &Path, archives: &[PathBuf], to_folder: bool, job: &Job) -> Result<Vec<PathBuf>, String> {
    let n = archives.len().max(1) as u64;
    let mut made = vec![];
    for (i, archive) in archives.iter().enumerate() {
        if job.cancel.load(Relaxed) { break; }
        let parent = archive.parent().unwrap_or_else(|| Path::new("/")).to_path_buf();
        let dest = if to_folder { parent.join(stem_of(archive)) } else { parent.clone() };
        let dest_existed = dest.exists();
        if to_folder { let _ = fs::create_dir_all(&dest); }
        let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        *job.status.lock().unwrap() = name.clone();
        let o = format!("-o{}", dest.display());
        let args = vec![
            "x".into(), "-sccUTF-8".into(), "-bsp1".into(), "-bso0".into(), "-bse2".into(), "-bb0".into(), "-y".into(), "-aou".into(),
            o, archive.display().to_string(),
        ];
        let (encrypted, tops) = probe_archive(bin, &parent, archive);
        // foto do destino tirada logo antes de cada tentativa (não antes da sonda nem
        // do diálogo): arquivo que o usuário criar no destino enquanto a sonda roda ou
        // o diálogo de senha espera não é parcial nosso e não pode ser apagado na
        // limpeza — sem listagem (cabeçalho cifrado) a limpeza apaga todo nome novo.
        let mut before = top_names(&dest);
        if !encrypted {
            match run_7z(bin, &parent, &args, job, i as u64, n) {
                Ok(()) => { if to_folder { made.push(dest); } continue; }
                Err(e) if password_error(&e) => { clean_partial(&dest, &before, &tops); }
                Err(e) => return Err(e),
            }
        }
        // Protegido por senha: pede, tenta, e senha errada pede de novo até o usuário cancelar.
        let mut wrong = false;
        loop {
            if job.cancel.load(Relaxed) { break; }
            let Some(pw) = job.ask_password(&name, wrong) else {
                job.cancel.store(true, Relaxed);
                // não deixa a pasta de destino vazia que nós criamos
                if to_folder && !dest_existed { let _ = fs::remove_dir(&dest); }
                break;
            };
            for name in top_names(&dest) {
                if !before.contains(&name) { before.push(name); }
            }
            match run_7z_pw(bin, &parent, &args, job, i as u64, n, Some(&pw)) {
                Ok(()) => { if to_folder { made.push(dest.clone()); } break; }
                Err(e) if password_error(&e) && !job.cancel.load(Relaxed) => {
                    clean_partial(&dest, &before, &tops);
                    wrong = true;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(made)
}

fn password_dialog(parent: &gtk::Window, archive: &str, wrong: bool, job: Arc<Job>, open: Rc<std::cell::Cell<bool>>) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .title(i18n::tr("arc_password_title"))
        .default_width(420)
        .resizable(false)
        .build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    let msg = gtk::Label::builder().label(i18n::trf("arc_password_ask", &[("name", archive)])).xalign(0.0).wrap(true).build();
    root.append(&msg);
    if wrong {
        let w = gtk::Label::builder().label(i18n::tr("arc_password_wrong")).xalign(0.0).wrap(true).build();
        w.add_css_class("error");
        root.append(&w);
    }
    let row = gtk::Box::builder().spacing(8).build();
    row.append(&gtk::Label::builder().label(i18n::tr("arc_password_label")).xalign(0.0).build());
    let entry = gtk::PasswordEntry::builder().hexpand(true).show_peek_icon(true).build();
    row.append(&entry);
    root.append(&row);
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    let ok = gtk::Button::with_label(&i18n::tr("extract"));
    ok.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&ok);
    root.append(&buttons);
    win.set_child(Some(&root));
    let done = Rc::new(std::cell::Cell::new(false));
    let finish = {
        let (win, job, open, done, entry) = (win.clone(), job.clone(), open.clone(), done.clone(), entry.clone());
        move |submit: bool| {
            if done.get() { return; }
            done.set(true);
            job.answer_password(submit.then(|| entry.text().to_string()));
            open.set(false);
            win.close();
        }
    };
    { let f = finish.clone(); ok.connect_clicked(move |_| f(true)); }
    { let f = finish.clone(); cancel.connect_clicked(move |_| f(false)); }
    { let f = finish.clone(); entry.connect_activate(move |_| f(true)); }
    { let f = finish; win.connect_close_request(move |_| { f(false); glib::Propagation::Proceed }); }
    win.present();
    entry.grab_focus();
}

fn show_job(parent: &gtk::Window, title: &str, job: Arc<Job>, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    let win = gtk::Window::builder()
        .transient_for(parent)
        .title(title)
        .default_width(440)
        .resizable(true)
        .build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
        .margin_start(14).margin_end(14).margin_top(14).margin_bottom(14).build();
    let cur = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    let bar = gtk::ProgressBar::new();
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    cancel.set_halign(gtk::Align::End);
    {
        let job = job.clone();
        cancel.connect_clicked(move |b| {
            job.cancel.store(true, Relaxed);
            job.pw_cv.notify_all();
            kill_group(job.pid.load(Relaxed));
            b.set_sensitive(false);
        });
    }
    for w in [cur.upcast_ref::<gtk::Widget>(), bar.upcast_ref(), cancel.upcast_ref()] { root.append(w); }
    win.set_child(Some(&root));
    win.present();
    let parent = parent.clone();
    let pw_open = Rc::new(std::cell::Cell::new(false));
    glib::timeout_add_local(Duration::from_millis(100), move || {
        if !pw_open.get() {
            let ask = job.pw_ask.lock().unwrap().as_ref().map(|a| (a.archive.clone(), a.wrong));
            if let Some((archive, wrong)) = ask {
                pw_open.set(true);
                password_dialog(&parent, &archive, wrong, job.clone(), pw_open.clone());
            }
        }
        cur.set_text(&job.status.lock().unwrap());
        if job.pulse.load(Relaxed) {
            bar.pulse();
        } else {
            let n = job.pct.load(Relaxed).min(100);
            bar.set_fraction(n as f64 / 100.0);
            bar.set_text(Some(&i18n::trf("arc_percent", &[("n", &n.to_string())])));
            bar.set_show_text(true);
        }
        if job.done.load(Relaxed) {
            win.close();
            let created = job.created.lock().unwrap().clone();
            let err = job.error.lock().unwrap().clone();
            let cancelled = job.cancel.load(Relaxed);
            on_done(if cancelled { vec![] } else { created });
            if let Some(e) = err.filter(|_| !cancelled) {
                alert(&parent, &i18n::tr("arc_failed"), &e);
            }
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

fn finish(job: &Job, result: Result<Vec<PathBuf>, String>) {
    match result {
        Ok(paths) => { *job.created.lock().unwrap() = paths; job.pct.store(100, Relaxed); }
        Err(e) => { if !job.cancel.load(Relaxed) { *job.error.lock().unwrap() = Some(e); } }
    }
    job.done.store(true, Relaxed);
}

fn run_shell(parent: &gtk::Window, title: &str, cmd: String, cwd: PathBuf, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    let job = Job::new(title.to_string(), true);
    show_job(parent, title, job.clone(), on_done);
    std::thread::spawn(move || {
        let mut command = Command::new("sh");
        command.process_group(0).current_dir(&cwd).arg("-c").arg(&cmd);
        match command.spawn() {
            Err(e) => finish(&job, Err(e.to_string())),
            Ok(mut child) => {
                job.pid.store(child.id(), Relaxed);
                loop {
                    if job.cancel.load(Relaxed) { kill_group(child.id()); break; }
                    match child.try_wait() {
                        Ok(Some(st)) => {
                            if !st.success() && !job.cancel.load(Relaxed) { *job.error.lock().unwrap() = Some(st.to_string()); }
                            break;
                        }
                        Ok(None) => std::thread::sleep(Duration::from_millis(150)),
                        Err(e) => { *job.error.lock().unwrap() = Some(e.to_string()); break; }
                    }
                }
                job.done.store(true, Relaxed);
            }
        }
    });
}

fn external(parent: &gtk::Window, id: &str, template: &str, files: &[PathBuf], archive: &Path, dest: &Path, title: &str, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    if template.trim().is_empty() {
        alert(parent, &i18n::tr("arc_failed"), &i18n::tr("arc_custom_empty"));
        return;
    }
    let Some(line) = launch_line(id, template) else {
        alert(parent, &i18n::tr("arc_failed"), &i18n::trf("arc_tool_missing", &[("name", id)]));
        return;
    };
    let cwd = common_parent(files);
    run_shell(parent, title, subst(&line, files, archive, dest), cwd, on_done);
}

fn remember(format: &str, level: u32) {
    let mut c = Settings::load();
    c.archive_format = format.to_string();
    c.archive_level = level;
    c.save();
}

pub fn compress(parent: &gtk::Window, paths: Vec<PathBuf>, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    if paths.is_empty() { return; }
    let cfg = Settings::load();
    let tool = if cfg.archive_tool.is_empty() { "gaveta".to_string() } else { cfg.archive_tool.clone() };
    if tool != "gaveta" {
        let template = if tool == "custom" { cfg.archive_custom_add.clone() } else {
            TOOLS.iter().find(|t| t.id == tool).map(|t| t.add.to_string()).unwrap_or_default()
        };
        let dir = common_parent(&paths);
        let fake = dir.join(final_name(&suggest(&paths), "7z"));
        external(parent, &tool, &template, &paths, &fake, &dir, &i18n::tr("arc_compressing"), on_done);
        return;
    }
    let Some(bin) = seven_zip() else {
        alert(parent, &i18n::tr("arc_failed"), &i18n::tr("arc_7z_missing"));
        return;
    };
    let default_dir = common_parent(&paths);
    let dest_dir = Rc::new(RefCell::new(default_dir.clone()));
    let win = gtk::Window::builder()
        .transient_for(parent)
        .title(i18n::tr("compress"))
        .default_width(500)
        .resizable(true)
        .build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    let name = gtk::Entry::builder().text(suggest(&paths)).hexpand(true).build();
    let dest_entry = gtk::Entry::builder().text(default_dir.display().to_string()).hexpand(true).build();
    let pick_dir = gtk::Button::with_label(&i18n::tr("arc_choose_folder"));
    let dest_box = gtk::Box::builder().spacing(6).build();
    dest_box.append(&dest_entry);
    dest_box.append(&pick_dir);

    let formats: Vec<&str> = FORMATS.iter().map(|(_, e)| *e).collect();
    let refs: Vec<&str> = formats.clone();
    let fmt = gtk::DropDown::from_strings(&refs);
    let cur = FORMATS.iter().position(|(id, _)| *id == cfg.archive_format).unwrap_or(0) as u32;
    fmt.set_selected(cur);
    let level_labels: Vec<String> = LEVELS.iter().map(|(_, k)| i18n::tr(k)).collect();
    let level_refs: Vec<&str> = level_labels.iter().map(|s| s.as_str()).collect();
    let level = gtk::DropDown::from_strings(&level_refs);
    let li = LEVELS.iter().position(|(n, _)| *n == cfg.archive_level).unwrap_or(2) as u32;
    level.set_selected(li);
    let where_l = gtk::Label::builder().xalign(0.0).wrap(true).build();
    where_l.add_css_class("dim-label");
    where_l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let row = |label: &str, w: &gtk::Widget| {
        let b = gtk::Box::builder().spacing(8).build();
        let l = gtk::Label::builder().label(label).xalign(0.0).width_request(115).build();
        w.set_hexpand(true);
        b.append(&l);
        b.append(w);
        b
    };
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let cancel = gtk::Button::with_label(&i18n::tr("cancel"));
    let ok = gtk::Button::with_label(&i18n::tr("arc_create"));
    ok.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&ok);
    root.append(&row(&i18n::tr("arc_name"), name.upcast_ref()));
    root.append(&row(&i18n::tr("arc_dest_folder"), dest_box.upcast_ref()));
    root.append(&row(&i18n::tr("arc_format"), fmt.upcast_ref()));
    root.append(&row(&i18n::tr("arc_level"), level.upcast_ref()));
    root.append(&where_l);
    root.append(&buttons);
    win.set_child(Some(&root));

    let paths_for_refresh = paths.clone();
    let refresh = {
        let (name, dest_entry, dest_dir, fmt, where_l, formats) =
            (name.clone(), dest_entry.clone(), dest_dir.clone(), fmt.clone(), where_l.clone(), formats.clone());
        move || {
            let txt = dest_entry.text().trim().to_string();
            let base_dir = if txt.is_empty() { common_parent(&paths_for_refresh) } else { PathBuf::from(txt) };
            *dest_dir.borrow_mut() = base_dir.clone();
            let ext = formats.get(fmt.selected() as usize).copied().unwrap_or("7z");
            let dest = base_dir.join(final_name(&name.text(), ext));
            where_l.set_text(&i18n::trf("arc_where", &[("path", &dest.display().to_string())]));
        }
    };
    refresh();
    {
        let (w, dest_entry, refresh) = (win.clone(), dest_entry.clone(), refresh.clone());
        pick_dir.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::new();
            dlg.set_title(&i18n::tr("arc_choose_folder"));
            let (dest_entry, refresh) = (dest_entry.clone(), refresh.clone());
            dlg.select_folder(Some(&w), gio::Cancellable::NONE, move |r| {
                if let Ok(folder) = r {
                    if let Some(p) = folder.path() {
                        dest_entry.set_text(&p.display().to_string());
                        refresh();
                    }
                }
            });
        });
    }
    { let r = refresh.clone(); name.connect_changed(move |_| r()); }
    { let r = refresh.clone(); dest_entry.connect_changed(move |_| r()); }
    { let r = refresh.clone(); fmt.connect_selected_notify(move |_| r()); }
    { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
    {
        let (w, parent, paths, dest_dir, formats) = (win.clone(), parent.clone(), paths.clone(), dest_dir.clone(), formats.clone());
        let (name, fmt, level) = (name.clone(), fmt.clone(), level.clone());
        ok.connect_clicked(move |_| {
            let ext = formats.get(fmt.selected() as usize).copied().unwrap_or("7z").to_string();
            let kind = ext.clone();
            let base = name.text().to_string();
            if bad_name(&base) { alert(&w, &i18n::tr("arc_failed"), &i18n::tr("arc_bad_name")); return; }
            let chosen_dir = dest_dir.borrow().clone();
            if chosen_dir.as_os_str().is_empty() {
                alert(&w, &i18n::tr("arc_failed"), &i18n::tr("arc_bad_name"));
                return;
            }
            if !chosen_dir.exists() {
                if let Err(e) = fs::create_dir_all(&chosen_dir) {
                    alert(&w, &i18n::tr("arc_failed"), &i18n::trf("path_error", &[("path", &chosen_dir.display().to_string()), ("error", &e.to_string())]));
                    return;
                }
            }
            let dest = chosen_dir.join(final_name(&base, &ext));
            if inside_sources(&dest, &paths) || paths.iter().any(|p| p == &dest) {
                alert(&w, &i18n::tr("arc_failed"), &i18n::tr("arc_inside"));
                return;
            }
            let lv = LEVELS.get(level.selected() as usize).map(|(n, _)| *n).unwrap_or(5);
            remember(&kind, lv);
            let start = {
                let (parent, paths, dest, bin, kind, on_done, w) = (parent.clone(), paths.clone(), dest.clone(), bin.clone(), kind.clone(), on_done.clone(), w.clone());
                move || {
                    w.close();
                    let job = Job::new(dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), false);
                    show_job(&parent, &i18n::tr("arc_compressing"), job.clone(), on_done.clone());
                    std::thread::spawn(move || {
                        let r = compress_with_7z(&bin, &paths, &dest, &kind, lv, &job).map(|_| vec![dest]);
                        finish(&job, r);
                    });
                }
            };
            if dest.exists() && !dest.is_dir() {
                let shown = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let msg = i18n::trf("arc_replace_ask", &[("name", &shown)]);
                let d = gtk::AlertDialog::builder().message(msg.as_str()).build();
                let (cancel_l, rep) = (i18n::tr("cancel"), i18n::tr("replace"));
                d.set_buttons(&[&cancel_l, &rep]);
                d.set_cancel_button(0);
                d.set_default_button(0);
                let dest2 = dest.clone();
                d.choose(Some(&w), gio::Cancellable::NONE, move |r| {
                    if matches!(r, Ok(1)) {
                        if fs::remove_file(&dest2).is_err() { return; }
                        start();
                    }
                });
            } else if dest.is_dir() {
                alert(&w, &i18n::tr("arc_failed"), &i18n::tr("arc_bad_name"));
            } else {
                start();
            }
        });
    }
    win.present();
}

pub fn extract(parent: &gtk::Window, paths: Vec<PathBuf>, to_folder: bool, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    let paths: Vec<PathBuf> = paths.into_iter().filter(|p| is_archive(p)).collect();
    if paths.is_empty() { return; }
    let cfg = Settings::load();
    let tool = if cfg.archive_tool.is_empty() { "gaveta".to_string() } else { cfg.archive_tool.clone() };
    let title = i18n::tr("arc_extracting");
    if tool != "gaveta" {
        let template = if tool == "custom" {
            if to_folder { cfg.archive_custom_extract_to.clone() } else { cfg.archive_custom_extract.clone() }
        } else {
            TOOLS.iter().find(|t| t.id == tool).map(|t| if to_folder { t.extract_to } else { t.extract_here }).unwrap_or("").to_string()
        };
        let dest = paths[0].parent().unwrap_or_else(|| Path::new("/")).to_path_buf();
        let dest = if to_folder { dest.join(stem_of(&paths[0])) } else { dest };
        external(parent, &tool, &template, &paths, &paths[0], &dest, &title, on_done);
        return;
    }
    let Some(bin) = seven_zip() else {
        alert(parent, &i18n::tr("arc_failed"), &i18n::tr("arc_7z_missing"));
        return;
    };
    let label = paths.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let job = Job::new(label, false);
    show_job(parent, &title, job.clone(), on_done);
    std::thread::spawn(move || {
        let r = extract_with_7z(&bin, &paths, to_folder, &job);
        finish(&job, r);
    });
}

pub fn prefs_page(cfg: &Rc<RefCell<Settings>>) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    let h = gtk::Label::builder().label(i18n::tr("arc_heading")).xalign(0.0).build();
    h.add_css_class("heading");
    root.append(&h);
    let help = gtk::Label::builder().label(i18n::tr("arc_help")).xalign(0.0).wrap(true).build();
    root.append(&help);
    let mut ids = vec!["gaveta".to_string()];
    let mut labels = vec![tool_label("gaveta")];
    for t in TOOLS {
        ids.push(t.id.to_string());
        labels.push(tool_label(t.id));
    }
    ids.push("custom".into());
    labels.push(tool_label("custom"));
    let cur = cfg.borrow().archive_tool.clone();
    let idx = ids.iter().position(|i| i == &cur).unwrap_or(0) as u32;
    let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
    let tool = gtk::DropDown::from_strings(&refs);
    tool.set_selected(idx);
    root.append(&labeled(&i18n::tr("arc_tool"), &tool));
    let formats: Vec<&str> = FORMATS.iter().map(|(_, e)| *e).collect();
    let fmt = gtk::DropDown::from_strings(&formats);
    let fi = FORMATS.iter().position(|(id, _)| *id == cfg.borrow().archive_format).unwrap_or(0) as u32;
    fmt.set_selected(fi);
    let fmt_row = labeled(&i18n::tr("arc_format"), &fmt);
    root.append(&fmt_row);
    let level_labels: Vec<String> = LEVELS.iter().map(|(_, k)| i18n::tr(k)).collect();
    let level_refs: Vec<&str> = level_labels.iter().map(|s| s.as_str()).collect();
    let level = gtk::DropDown::from_strings(&level_refs);
    let li = LEVELS.iter().position(|(n, _)| *n == cfg.borrow().archive_level).unwrap_or(2) as u32;
    level.set_selected(li);
    let level_row = labeled(&i18n::tr("arc_level"), &level);
    root.append(&level_row);
    let custom = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
    let add = gtk::Entry::builder().text(cfg.borrow().archive_custom_add.clone()).hexpand(true).placeholder_text("7z a %A %F").build();
    let here = gtk::Entry::builder().text(cfg.borrow().archive_custom_extract.clone()).hexpand(true).placeholder_text("7z x %F -o%P").build();
    let to = gtk::Entry::builder().text(cfg.borrow().archive_custom_extract_to.clone()).hexpand(true).placeholder_text("7z x %F -o%D").build();
    custom.append(&labeled(&i18n::tr("arc_custom_add"), &add));
    custom.append(&labeled(&i18n::tr("arc_custom_extract"), &here));
    custom.append(&labeled(&i18n::tr("arc_custom_extract_to"), &to));
    let ph = gtk::Label::builder().label(i18n::tr("arc_placeholders")).xalign(0.0).wrap(true).build();
    ph.add_css_class("dim-label");
    custom.append(&ph);
    root.append(&custom);
    let apply_vis = {
        let (ids, custom, fmt_row, level_row) = (ids.clone(), custom.clone(), fmt_row.clone(), level_row.clone());
        move |sel: u32| {
            let id = ids.get(sel as usize).map(|s| s.as_str()).unwrap_or("gaveta");
            custom.set_visible(id == "custom");
            let own = id == "gaveta";
            fmt_row.set_sensitive(own);
            level_row.set_sensitive(own);
        }
    };
    apply_vis(idx);
    {
        let (ids, cfg) = (ids.clone(), cfg.clone());
        let apply_vis = apply_vis.clone();
        tool.connect_selected_notify(move |d| {
            let id = ids.get(d.selected() as usize).cloned().unwrap_or_else(|| "gaveta".into());
            { let mut c = cfg.borrow_mut(); c.archive_tool = id; c.save(); }
            apply_vis(d.selected());
        });
    }
    {
        let cfg = cfg.clone();
        fmt.connect_selected_notify(move |d| {
            let id = FORMATS.get(d.selected() as usize).map(|(i, _)| *i).unwrap_or("7z");
            let mut c = cfg.borrow_mut(); c.archive_format = id.into(); c.save();
        });
    }
    {
        let cfg = cfg.clone();
        level.connect_selected_notify(move |d| {
            let n = LEVELS.get(d.selected() as usize).map(|(n, _)| *n).unwrap_or(5);
            let mut c = cfg.borrow_mut(); c.archive_level = n; c.save();
        });
    }
    let save_custom = {
        let (cfg, add, here, to) = (cfg.clone(), add.clone(), here.clone(), to.clone());
        move || {
            let mut c = cfg.borrow_mut();
            c.archive_custom_add = add.text().to_string();
            c.archive_custom_extract = here.text().to_string();
            c.archive_custom_extract_to = to.text().to_string();
            c.save();
        }
    };
    { let s = save_custom.clone(); add.connect_changed(move |_| s()); }
    { let s = save_custom.clone(); here.connect_changed(move |_| s()); }
    { let s = save_custom; to.connect_changed(move |_| s()); }
    root
}

fn tool_label(id: &str) -> String {
    let name = match id {
        "gaveta" => i18n::tr("arc_tool_gaveta"),
        "custom" => i18n::tr("arc_tool_custom"),
        _ => TOOLS.iter().find(|t| t.id == id).map(|t| t.title.to_string()).unwrap_or_else(|| id.to_string()),
    };
    if id != "custom" && !tool_available(id) { format!("{name} ({})", i18n::tr("arc_not_installed")) } else { name }
}

fn labeled(caption: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::builder().spacing(8).build();
    b.append(&gtk::Label::builder().label(caption).xalign(0.0).build());
    widget.set_hexpand(true);
    b.append(widget);
    b
}

#[cfg(test)]
mod tests {
    use super::{parse_probe, partial_name, password_error};

    #[test]
    fn detects_password_errors() {
        assert!(password_error("ERROR: Wrong password : segredo.txt"));
        assert!(password_error("Cannot open encrypted archive. Wrong password?"));
        assert!(password_error("ERROR: Data Error in encrypted file. Wrong password?"));
        assert!(!password_error("ERROR: CRC Failed : arquivo.txt"));
        assert!(!password_error(""));
    }

    #[test]
    fn probe_keeps_first_item_top() {
        // caminho absoluto do arquivo: o primeiro item de topo não pode ser descartado
        let text = "Path = /home/victor/teste.zip\nType = zip\n----------\n\
                    Path = pasta/a.txt\nEncrypted = +\nPath = b.txt\nEncrypted = +\n";
        let (encrypted, tops) = parse_probe(text, "");
        assert!(encrypted);
        assert_eq!(tops, vec!["pasta".to_string(), "b.txt".to_string()]);
        // cabeçalho cifrado: só o próprio arquivo é listado, nenhum item
        let (encrypted, tops) = parse_probe("Path = /home/victor/teste.7z\n", "Cannot open encrypted archive. Wrong password?");
        assert!(encrypted);
        assert!(tops.is_empty());
        // itens com "./" ou "/" na frente: o topo é o primeiro componente real
        let text = "Path = /home/victor/teste.zip\n----------\nPath = ./a.txt\nEncrypted = +\nPath = /pasta/b.txt\nEncrypted = +\n";
        let (_, tops) = parse_probe(text, "");
        assert_eq!(tops, vec!["a.txt".to_string(), "pasta".to_string()]);
    }

    #[test]
    fn partial_name_only_matches_archive_tops_and_aou_renames() {
        let tops = vec!["a.txt".to_string(), "pasta".to_string(), "README".to_string()];
        assert!(partial_name("a.txt", &tops));
        assert!(partial_name("a_1.txt", &tops));
        assert!(partial_name("a_12.txt", &tops));
        assert!(partial_name("pasta_1", &tops));
        assert!(partial_name("README_2", &tops));
        // vizinhos parecidos não são parciais
        assert!(!partial_name("a_backup.txt", &tops));
        assert!(!partial_name("a_1.txt.bak", &tops));
        assert!(!partial_name("pasta_nova", &tops));
        assert!(!partial_name("outro.txt", &tops));
        // sem listagem (cabeçalho cifrado), todo nome novo conta
        assert!(partial_name("qualquer", &[]));
    }
}
