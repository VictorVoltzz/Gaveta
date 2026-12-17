// Sons de aviso (como o Dolphin): toca o som de evento do tema de sons do sistema em confirmações perigosas
// (excluir de vez, esvaziar a lixeira) e em erros. Usa o primeiro player disponível e ignora a falta de todos.
use std::process::{Command, Stdio};

pub fn play(event: &str) {
    if !crate::settings::Settings::load().notification_sounds { return; }
    let ev = event.to_string();
    std::thread::spawn(move || {
        let run = |bin: &str, args: &[&str]| Command::new(bin).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().map_or(false, |s| s.success());
        if run("canberra-gtk-play", &["-i", &ev, "-d", "Gaveta"]) { return; }
        for dir in ["/usr/share/sounds/freedesktop/stereo", "/usr/share/sounds/ocean/stereo", "/usr/share/sounds/Yaru/stereo"] {
            for ext in ["oga", "ogg", "wav"] {
                let f = format!("{dir}/{ev}.{ext}");
                if std::path::Path::new(&f).exists() && (run("pw-play", &[&f]) || run("paplay", &[&f]) || run("ogg123", &["-q", &f])) { return; }
            }
        }
    });
}
