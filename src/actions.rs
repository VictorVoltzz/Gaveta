// Ações do Nemo (.nemo_action): lidas de ~/.local/share/nemo/actions e <dados do sistema>/nemo/actions.
use gtk::{gio, glib, prelude::*};
use std::path::{Path, PathBuf};

pub struct Action {
    pub id: String,     // nome do arquivo .nemo_action (é o que o Nemo usa para ativar/desativar)
    pub name: String,
    pub icon: Option<String>,
    pub origin: String, // autor (depois do @ no nome) ou "Ação do Nemo"/"Ação do Gaveta"
    pub path: PathBuf,
    exec: String,
    selection: String,
    exts: Vec<String>,
    mimes: Vec<String>,
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() { if depth > 0 { walk(&p, depth - 1, out); } }
        else if p.extension().map_or(false, |x| x == "nemo_action") { out.push(p); }
    }
}

// Autor = o que vem depois do último "@" no nome do arquivo ou da pasta que o contém.
fn origin_of(p: &Path, own: bool) -> String {
    let from = |s: &str| s.rsplit_once('@').map(|(_, a)| a.to_string()).filter(|a| !a.is_empty());
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    from(&stem)
        .or_else(|| p.parent().and_then(|d| d.file_name()).and_then(|n| from(&n.to_string_lossy())))
        .unwrap_or_else(|| if own { "Ação do Gaveta".into() } else { "Ação do Nemo".into() })
}

// Pasta das ações personalizadas do Gaveta (~/.local/share/gaveta/actions).
pub fn user_dir() -> PathBuf { glib::user_data_dir().join("gaveta/actions") }

// Pasta a mostrar para um item da lista do menu: a pasta do arquivo da ação externa; para item
// interno do Gaveta (sem arquivo), a pasta das ações personalizadas, onde o usuário pode pôr as suas.
pub fn folder_of(path: Option<&Path>) -> PathBuf {
    path.and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or_else(user_dir)
}

// Ações do Gaveta (~/.local/share/gaveta/actions) e, se `nemo` for verdadeiro, as do Nemo.
pub fn load(nemo: bool) -> Vec<Action> {
    let mut dirs = vec![(user_dir(), true)];
    if nemo {
        dirs.push((glib::user_data_dir().join("nemo/actions"), false));
        dirs.extend(glib::system_data_dirs().into_iter().map(|d| (d.join("nemo/actions"), false)));
    }
    let mut out: Vec<Action> = vec![];
    for (d, own) in dirs {
        let mut files = vec![];
        walk(&d, 2, &mut files);
        for p in files {
            const G: &str = "Nemo Action";
            let id = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if out.iter().any(|a| a.id == id) { continue; } // o do usuário vale mais que o do sistema
            let kf = glib::KeyFile::new();
            if kf.load_from_file(&p, glib::KeyFileFlags::NONE).is_err() { continue; }
            let (Ok(exec), Ok(name)) = (kf.string(G, "Exec"), kf.locale_string(G, "Name", None)) else { continue };
            if !kf.boolean(G, "Active").unwrap_or(true) { continue; }
            let list = |k: &str| kf.string_list(G, k).map(|v| v.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap_or_default();
            out.push(Action {
                id,
                name: name.to_string(),
                exec: exec.to_string(),
                icon: kf.string(G, "Icon-Name").ok().map(|s| s.to_string()),
                origin: origin_of(&p, own),
                path: p.clone(),
                selection: kf.string(G, "Selection").map(|s| s.to_lowercase()).unwrap_or_else(|_| "s".into()),
                exts: list("Extensions"),
                mimes: list("Mimetypes"),
            });
        }
    }
    out
}

fn sq(s: impl AsRef<std::ffi::OsStr>) -> String { glib::shell_quote(s).to_string_lossy().into_owned() }

impl Action {
    pub fn applies(&self, files: &[gio::FileInfo]) -> bool {
        let n = files.len();
        let ok = match self.selection.as_str() {
            "s" => n == 1,
            "m" => n > 1,
            "any" | "notnone" => n >= 1,
            k => k.parse::<usize>().map_or(false, |c| n == c),
        };
        if !ok || n == 0 { return false; }
        let any = |l: &Vec<String>| l.is_empty() || l.iter().any(|s| s.eq_ignore_ascii_case("any"));
        let ext_ok = any(&self.exts) || files.iter().all(|f| {
            let is_dir = f.file_type() == gio::FileType::Directory;
            let ext = std::path::Path::new(f.display_name().as_str()).extension().map(|e| e.to_string_lossy().to_lowercase());
            self.exts.iter().any(|x| {
                let x = x.to_lowercase();
                (x == "dir" && is_dir) || (x == "none" && ext.is_none() && !is_dir) || ext.as_deref() == Some(x.trim_start_matches('.'))
            })
        });
        let mime_ok = any(&self.mimes) || files.iter().all(|f| {
            let ct = f.content_type().map(|c| c.to_string()).unwrap_or_default();
            self.mimes.iter().any(|m| m.strip_suffix("/*").map_or(ct == *m, |pre| ct.starts_with(&format!("{pre}/"))))
        });
        ext_ok && mime_ok
    }

    // Substitui %F (caminhos), %U (URIs), %P (pasta), %f (nome), %e (nome sem extensão); tudo entre aspas de shell.
    pub fn run(&self, files: &[gio::FileInfo]) {
        let paths: Vec<std::path::PathBuf> = files.iter()
            .filter_map(|f| f.attribute_object("standard::file").and_downcast::<gio::File>().and_then(|g| g.path())).collect();
        let Some(first) = paths.first() else { return };
        let parent = first.parent().unwrap_or(first);
        let qf = paths.iter().map(sq).collect::<Vec<_>>().join(" ");
        let qu = paths.iter().map(|p| sq(gio::File::for_path(p).uri().as_str())).collect::<Vec<_>>().join(" ");
        let mut cmd = String::new();
        let mut it = self.exec.chars();
        while let Some(c) = it.next() {
            if c != '%' { cmd.push(c); continue; }
            match it.next() {
                Some('F') => cmd += &qf,
                Some('U') => cmd += &qu,
                Some('P') => cmd += &sq(parent),
                Some('f') => cmd += &sq(first.file_name().unwrap_or_default()),
                Some('e') => cmd += &sq(first.file_stem().unwrap_or_default()),
                Some('%') => cmd.push('%'),
                Some(o) => { cmd.push('%'); cmd.push(o); }
                None => cmd.push('%'),
            }
        }
        let _ = std::process::Command::new("sh").arg("-c").arg(&cmd).current_dir(parent).spawn();
    }
}

// Executa um comando com %F, %U, %P, %f e %e (a mesma substituição das ações .nemo_action).
pub fn run_command(exec: &str, paths: &[std::path::PathBuf]) {
    let Some(first) = paths.first() else { return };
    let parent = first.parent().unwrap_or(first);
    let qf = paths.iter().map(sq).collect::<Vec<_>>().join(" ");
    let qu = paths.iter().map(|p| sq(gio::File::for_path(p).uri().as_str())).collect::<Vec<_>>().join(" ");
    let mut cmd = String::new();
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        if c != '%' { cmd.push(c); continue; }
        match it.next() {
            Some('F') => cmd += &qf,
            Some('U') => cmd += &qu,
            Some('P') => cmd += &sq(parent),
            Some('f') => cmd += &sq(first.file_name().unwrap_or_default()),
            Some('e') => cmd += &sq(first.file_stem().unwrap_or_default()),
            Some('%') => cmd.push('%'),
            Some(o) => { cmd.push('%'); cmd.push(o); }
            None => cmd.push('%'),
        }
    }
    let _ = std::process::Command::new("sh").arg("-c").arg(&cmd).current_dir(parent).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_of_action_and_builtin() {
        assert_eq!(
            folder_of(Some(Path::new("/home/u/.local/share/nemo/actions/autor@x/teste.nemo_action"))),
            PathBuf::from("/home/u/.local/share/nemo/actions/autor@x")
        );
        assert_eq!(folder_of(None), user_dir());
        assert!(user_dir().ends_with("gaveta/actions"));
    }
}
