// Ícones coloridos ou simbólicos. No modo colorido tenta primeiro o nome sem "-symbolic" e, se o tema não
// tiver, cai no simbólico. Duas opções independentes: barra lateral e botões.
use gtk::gio;
use std::cell::Cell;

thread_local! {
    static BUTTONS: Cell<bool> = Cell::new(false);
    static SIDEBAR: Cell<bool> = Cell::new(false);
}

pub fn set_symbolic(buttons: bool, sidebar: bool) {
    BUTTONS.with(|c| c.set(buttons));
    SIDEBAR.with(|c| c.set(sidebar));
}

pub fn is_symbolic(sidebar: bool) -> bool {
    if sidebar { SIDEBAR.with(|c| c.get()) } else { BUTTONS.with(|c| c.get()) }
}

// Lista vazia faz o GLib falhar em g_themed_icon_update_names (init_names[0] == NULL) e o GTK
// derruba o processo em seguida ao ler os nomes. Ações .nemo_action sem Icon-Name caem aqui.
fn from_names(names: &[String]) -> gio::ThemedIcon {
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).filter(|s| !s.is_empty()).collect();
    if refs.is_empty() { gio::ThemedIcon::new("image-missing") } else { gio::ThemedIcon::from_names(&refs) }
}

pub fn themed(base: &[&str], sidebar: bool) -> gio::ThemedIcon {
    let mut names: Vec<String> = vec![];
    if !is_symbolic(sidebar) {
        for n in base {
            let s = n.trim().trim_end_matches("-symbolic").to_string();
            if !s.is_empty() && !names.contains(&s) { names.push(s); }
        }
    }
    for n in base {
        let s = n.trim().to_string();
        if !s.is_empty() && !names.contains(&s) { names.push(s); }
    }
    from_names(&names)
}

// Ícone com o estilo escolhido por quem chama (ex.: menu de contexto), independente das opções gerais.
pub fn themed_forced(base: &[&str], symbolic: bool) -> gio::ThemedIcon {
    let mut names: Vec<String> = vec![];
    for n in base {
        let b = n.trim().trim_end_matches("-symbolic");
        if b.is_empty() { continue; }
        let (a, c) = if symbolic { (format!("{b}-symbolic"), b.to_string()) } else { (b.to_string(), format!("{b}-symbolic")) };
        for x in [a, c] { if !names.contains(&x) { names.push(x); } }
    }
    from_names(&names)
}
