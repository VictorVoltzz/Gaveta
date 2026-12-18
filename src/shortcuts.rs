// Atalhos de teclado: tabela única (padrões no estilo do Nemo), aplicação no `gtk::Application` e a página
// "Atalhos" das preferências, onde o usuário muda, remove ou restaura cada um. Só o que o usuário mudou
// vai para `config.toml` (campo `shortcuts`); o resto continua vindo desta tabela.
use crate::{i18n, icons, settings::Settings};
use gtk::{gdk, gio, glib, glib::translate::IntoGlib, prelude::*};
use std::{cell::RefCell, rc::Rc};

pub struct Def {
    pub action: &'static str,         // nome completo da ação (\"win.copy\")
    pub label: &'static str,          // chave de tradução do nome
    pub group: &'static str,          // chave de tradução do grupo
    pub icons: &'static [&'static str],
    pub defaults: &'static [&'static str],
}

const F: &str = "menu_file";
const E: &str = "menu_edit";
const V: &str = "menu_view";
const G: &str = "menu_go";
const B: &str = "bookmarks";
const T: &str = "sc_tabs";
const H: &str = "menu_help";

macro_rules! d {
    ($a:expr, $l:expr, $g:expr, [$($i:expr),*], [$($k:expr),*]) => {
        Def { action: $a, label: $l, group: $g, icons: &[$($i),*], defaults: &[$($k),*] }
    };
}

pub const DEFS: &[Def] = &[
    // Arquivo
    d!("win.new-tab", "new_tab", F, ["tab-new"], ["<Control>t"]),
    d!("win.new-window", "mn_new_window", F, ["window-new"], ["<Control>n"]),
    d!("win.new-folder", "new_folder", F, ["folder-new"], ["<Control><Shift>n"]),
    d!("win.open", "open", F, ["document-open"], ["<Control>o", "<Alt>Down"]),
    d!("win.open-tab", "open_tab", F, ["tab-new"], ["<Control><Shift>t"]),
    d!("win.open-new-window", "mn_open_new_window", F, ["window-new"], ["<Control><Shift>o"]),
    d!("win.open-terminal", "mn_open_terminal", F, ["utilities-terminal"], ["<Shift>F4"]),
    d!("win.open-as-root", "mn_open_root", F, ["dialog-password"], []),
    d!("win.follow-link", "mn_follow_link", F, ["go-jump"], []),
    d!("win.open-containing", "mn_open_containing", F, ["go-jump"], ["<Control><Alt>o"]),
    d!("win.connect-server", "mn_connect_server", F, ["network-server"], []),
    d!("win.props", "properties", F, ["document-properties"], ["<Alt>Return", "<Control>i"]),
    d!("win.close-tab", "close_tab", F, ["window-close"], ["<Control>w"]),
    d!("win.close-all", "mn_close_all", F, ["application-exit"], ["<Control>q"]),
    // Editar
    d!("win.undo", "undo", E, ["edit-undo"], ["<Control>z"]),
    d!("win.redo", "redo", E, ["edit-redo"], ["<Control><Shift>z", "<Control>y"]),
    d!("win.cut", "cut", E, ["edit-cut"], ["<Control>x"]),
    d!("win.copy", "copy", E, ["edit-copy"], ["<Control>c"]),
    d!("win.paste", "paste", E, ["edit-paste"], ["<Control>v"]),
    d!("win.paste-link", "mn_paste_link", E, ["insert-link"], ["<Control><Shift>v"]),
    d!("win.paste-into", "mn_paste_into", E, ["edit-paste"], []),
    d!("win.select-all", "select_all", E, ["edit-select-all"], ["<Control>a"]),
    d!("win.select-pattern", "mn_select_pattern", E, ["edit-select"], ["<Control>s"]),
    d!("win.invert-selection", "invert_selection", E, ["edit-select-all"], ["<Control><Shift>i"]),
    d!("win.duplicate", "mn_duplicate", E, ["edit-copy"], []),
    d!("win.make-link", "mn_make_link", E, ["insert-link"], []),
    d!("win.rename", "rename", E, ["edit-rename", "document-edit"], ["F2"]),
    d!("win.trash", "trash", E, ["user-trash"], []),
    d!("win.delete-key", "trash", E, ["user-trash"], ["Delete", "KP_Delete"]),
    d!("win.delete", "delete_forever", E, ["edit-delete"], ["<Shift>Delete"]),
    d!("win.empty-trash", "mn_empty_trash", E, ["user-trash-full", "user-trash"], []),
    d!("win.prefs", "prefs", E, ["preferences-system", "toolbox"], ["<Control>comma"]),
    // Exibir
    d!("win.refresh", "refresh", V, ["view-refresh"], ["F5", "<Control>r"]),
    d!("win.toggle-sidebar", "mn_show_sidebar", V, ["sidebar-show"], ["F9"]),
    d!("win.menubar", "menu_bar", V, ["open-menu"], ["<Control>m"]),
    d!("win.toggle-statusbar", "mn_statusbar", V, [], []),
    d!("win.split", "mn_extra_pane", V, ["view-dual"], ["F3"]),
    d!("win.toggle-preview", "mn_preview_pane", V, ["view-reveal"], ["F7"]),
    d!("win.edit-location", "edit_location", V, ["edit"], ["<Control>l"]),
    d!("win.toggle-hidden", "mn_show_hidden", V, ["view-reveal"], ["<Control>h"]),
    d!("win.toggle-thumbnails", "tb_thumbnails", V, ["image-x-generic"], []),
    d!("win.reset-view", "mn_reset_view", V, ["view-restore"], []),
    d!("win.zoom-in", "zoom_in", V, ["zoom-in"], ["<Control>plus", "<Control>equal", "<Control>KP_Add"]),
    d!("win.zoom-out", "zoom_out", V, ["zoom-out"], ["<Control>minus", "<Control>KP_Subtract"]),
    d!("win.zoom-reset", "zoom_reset", V, ["zoom-original"], ["<Control>0"]),
    d!("win.view-grid", "view_icons", V, ["view-grid"], ["<Control>1"]),
    d!("win.view-list", "view_list", V, ["view-list"], ["<Control>2"]),
    d!("win.view-compact", "mn_view_compact", V, ["view-compact", "view-grid"], ["<Control>3"]),
    // Ir
    d!("win.up", "up", G, ["go-up"], ["<Alt>Up"]),
    d!("win.back", "back", G, ["go-previous"], ["<Alt>Left"]),
    d!("win.forward", "forward", G, ["go-next"], ["<Alt>Right"]),
    d!("win.split-same-location", "mn_same_location", G, [], ["<Alt>s"]),
    d!("win.split-switch-pane", "mn_switch_pane", G, [], ["F6"]),
    d!("win.go-home", "home", G, ["user-home", "go-home"], ["<Alt>Home"]),
    d!("win.go-desktop", "desktop", G, ["user-desktop"], []),
    d!("win.go-root", "filesystem", G, ["drive-harddisk", "computer"], []),
    d!("win.go-templates", "mn_go_templates", G, ["folder-templates"], []),
    d!("win.go-trash", "mn_go_trash", G, ["user-trash"], []),
    d!("win.find", "mn_search", G, ["edit-find", "system-search"], ["<Control>f"]),
    // Marcadores
    d!("win.add-bookmark", "add_bookmark", B, ["bookmark-new"], ["<Control>d"]),
    d!("win.edit-bookmarks", "edit_bookmarks", B, ["user-bookmarks", "bookmarks"], ["<Control>b"]),
    // Abas (no Nemo só existem como atalho)
    d!("win.tabs-prev", "mn_tab_prev", T, ["go-previous"], ["<Control>Page_Up"]),
    d!("win.tabs-next", "mn_tab_next", T, ["go-next"], ["<Control>Page_Down"]),
    d!("win.tabs-move-left", "mn_tab_left", T, [], ["<Shift><Control>Page_Up"]),
    d!("win.tabs-move-right", "mn_tab_right", T, [], ["<Shift><Control>Page_Down"]),
    // Ajuda
    d!("win.shortcuts", "mn_shortcuts", H, ["input-keyboard"], ["<Control>F1"]),
    d!("win.about", "about", H, ["help-about"], []),
];

pub fn def(action: &str) -> Option<&'static Def> { DEFS.iter().find(|d| d.action == action) }

fn defaults_of(d: &Def) -> Vec<String> { d.defaults.iter().map(|s| s.to_string()).collect() }

// Atalhos em vigor: o que o usuário definiu (pode ser vazio = sem atalho) ou o padrão.
pub fn accels_for(d: &Def, cfg: &Settings) -> Vec<String> {
    cfg.shortcuts.get(d.action).cloned().unwrap_or_else(|| defaults_of(d))
}

// Entrega todos os atalhos ao `Application`. Chamado na abertura e a cada mudança na página de atalhos.
pub fn apply(app: &gtk::Application) {
    let cfg = Settings::load();
    for d in DEFS {
        let v = accels_for(d, &cfg);
        let refs: Vec<&str> = v.iter().map(|s| s.as_str()).collect();
        app.set_accels_for_action(d.action, &refs);
    }
}

// Tira todos os atalhos enquanto um campo de texto está sendo editado direto na lista (senão Delete, Ctrl+A etc.
// acionariam comandos de arquivo em vez de editar o texto). `apply` os devolve.
pub fn suspend(app: &gtk::Application) {
    for d in DEFS { app.set_accels_for_action(d.action, &[]); }
}

// Quantos campos de texto da janela estão com foco agora. Os atalhos do aplicativo (Ctrl+A, Ctrl+V, Delete…)
// são resolvidos antes de a tecla chegar ao campo, então sem suspender o Ctrl+A selecionava os arquivos e o
// Ctrl+V colava arquivo em vez de editar o texto da barra de caminho/busca. Contador porque o foco pode
// passar de um campo a outro (sai de um, entra no outro) sem os atalhos voltarem no meio.
thread_local! {
    static FOCUSED_FIELDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Suspende os atalhos enquanto `widget` (campo de texto da janela principal) estiver com foco.
pub fn suspend_while_focused(widget: &impl IsA<gtk::Widget>) {
    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(|_| {
        FOCUSED_FIELDS.with(|c| {
            let n = c.get() + 1;
            c.set(n);
            if n == 1 { if let Some(a) = app() { suspend(&a); } }
        });
    });
    focus.connect_leave(|_| {
        FOCUSED_FIELDS.with(|c| {
            let n = c.get().saturating_sub(1);
            c.set(n);
            if n == 0 { if let Some(a) = app() { apply(&a); } }
        });
    });
    widget.add_controller(focus);
}

fn app() -> Option<gtk::Application> { gio::Application::default().and_downcast::<gtk::Application>() }

fn label_of(accels: &[String]) -> String {
    let v: Vec<String> = accels.iter().filter_map(|a| {
        let (k, m) = gtk::accelerator_parse(a.as_str())?;
        Some(gtk::accelerator_get_label(k, m).to_string())
    }).collect();
    if v.is_empty() { i18n::tr("sc_none") } else { v.join("  /  ") }
}

fn is_modifier_key(k: gdk::Key) -> bool {
    let n: u32 = k.into_glib();
    (0xffe1..=0xffee).contains(&n) || (0xfe01..=0xfe13).contains(&n)
}

fn commit(cfg: &Rc<RefCell<Settings>>, action: &str, accels: Vec<String>) {
    let Some(d) = def(action) else { return };
    {
        let mut c = cfg.borrow_mut();
        if accels == defaults_of(d) { c.shortcuts.remove(action); } else { c.shortcuts.insert(action.to_string(), accels); }
        c.save();
    }
    if let Some(a) = app() { apply(&a); }
}

// Quem já usa essa combinação (que não seja a própria ação).
fn owner_of(cfg: &Settings, accel: &str, except: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.action != except && accels_for(d, cfg).iter().any(|a| a == accel))
}

// Janela que espera a nova combinação de teclas para a ação `d`.
fn capture(parent: &gtk::Window, cfg: &Rc<RefCell<Settings>>, d: &'static Def, done: Rc<dyn Fn()>) {
    let name = i18n::tr(d.label);
    let win = gtk::Window::builder().transient_for(parent).modal(true).title(i18n::tr("sc_change_title"))
        .default_width(420).resizable(false).build();
    let msg = gtk::Label::builder().label(i18n::trf("sc_press", &[("name", name.as_str())])).wrap(true).justify(gtk::Justification::Center)
        .margin_top(24).margin_bottom(24).margin_start(24).margin_end(24).build();
    win.set_child(Some(&msg));
    let pending: Rc<RefCell<Option<String>>> = Rc::default();
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let (w, cfg, msg, pending, done) = (win.clone(), cfg.clone(), msg.clone(), pending.clone(), done.clone());
        keys.connect_key_pressed(move |_, key, _, state| {
            if is_modifier_key(key) { return glib::Propagation::Stop; }
            let mods = state & gtk::accelerator_get_default_mod_mask();
            if key == gdk::Key::Escape && mods.is_empty() { w.close(); return glib::Propagation::Stop; }
            if key == gdk::Key::BackSpace && mods.is_empty() {
                commit(&cfg, d.action, vec![]);
                done();
                w.close();
                return glib::Propagation::Stop;
            }
            // Enter confirma a troca quando a combinação já pertence a outro comando
            if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter) && mods.is_empty() {
                if let Some(acc) = pending.borrow_mut().take() {
                    steal_and_set(&cfg, d, &acc);
                    done();
                    w.close();
                    return glib::Propagation::Stop;
                }
            }
            let lower = key.to_lower();
            if !gtk::accelerator_valid(lower, mods) { return glib::Propagation::Stop; }
            let acc = gtk::accelerator_name(lower, mods).to_string();
            let other = owner_of(&cfg.borrow(), &acc, d.action);
            if let Some(o) = other {
                let keys = label_of(&[acc.clone()]);
                msg.set_text(&i18n::trf("sc_conflict", &[("keys", keys.as_str()), ("other", i18n::tr(o.label).as_str())]));
                *pending.borrow_mut() = Some(acc);
            } else {
                steal_and_set(&cfg, d, &acc);
                done();
                w.close();
            }
            glib::Propagation::Stop
        });
    }
    win.add_controller(keys);
    win.present();
}

// Dá a combinação a `d` (e a tira de quem a tinha).
fn steal_and_set(cfg: &Rc<RefCell<Settings>>, d: &'static Def, acc: &str) {
    let other = owner_of(&cfg.borrow(), acc, d.action);
    if let Some(o) = other {
        let mut left = accels_for(o, &cfg.borrow());
        left.retain(|a| a != acc);
        commit(cfg, o.action, left);
    }
    commit(cfg, d.action, vec![acc.to_string()]);
}

// Página das preferências: lista de comandos agrupados, com busca.
pub fn page(cfg: &Rc<RefCell<Settings>>, parent: &gtk::Window) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    let hint = gtk::Label::builder().label(i18n::tr("sc_hint")).xalign(0.0).wrap(true).build();
    hint.add_css_class("dim-label");
    root.append(&hint);

    let search = gtk::SearchEntry::builder().placeholder_text(i18n::tr("sc_search")).build();
    root.append(&search);

    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    list.add_css_class("boxed-list");
    let btns: Rc<RefCell<Vec<(&'static Def, gtk::Button, gtk::Button)>>> = Rc::default();

    let refresh: Rc<dyn Fn()> = {
        let (cfg, btns) = (cfg.clone(), btns.clone());
        Rc::new(move || {
            let c = cfg.borrow();
            for (d, b, r) in btns.borrow().iter() {
                b.set_label(&label_of(&accels_for(d, &c)));
                r.set_sensitive(c.shortcuts.contains_key(d.action));
            }
        })
    };

    for d in DEFS {
        let row = gtk::ListBoxRow::new();
        row.set_activatable(false);
        row.set_widget_name(&i18n::tr(d.group));
        let text = format!("{} {}", i18n::tr(d.label), i18n::tr(d.group)).to_lowercase();
        unsafe { row.set_data("sc-text", text); }
        let b = gtk::Box::builder().spacing(10).margin_top(5).margin_bottom(5).margin_start(8).margin_end(8).build();
        let img = gtk::Image::from_gicon(&icons::themed(d.icons, false));
        img.set_pixel_size(16);
        if d.icons.is_empty() { img.set_icon_name(None); }
        b.append(&img);
        b.append(&gtk::Label::builder().label(i18n::tr(d.label)).xalign(0.0).hexpand(true).build());
        let key_btn = gtk::Button::builder().tooltip_text(i18n::tr("sc_click_to_edit")).width_request(190).build();
        let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
        reset.set_tooltip_text(Some(&i18n::tr("sc_reset")));
        reset.add_css_class("flat");
        {
            let (p, c, r) = (parent.clone(), cfg.clone(), refresh.clone());
            key_btn.connect_clicked(move |_| capture(&p, &c, d, r.clone()));
        }
        {
            let (c, r) = (cfg.clone(), refresh.clone());
            reset.connect_clicked(move |_| { commit(&c, d.action, defaults_of(d)); r(); });
        }
        b.append(&key_btn);
        b.append(&reset);
        row.set_child(Some(&b));
        list.append(&row);
        btns.borrow_mut().push((d, key_btn, reset));
    }
    refresh();

    list.set_header_func(|row, before| {
        if before.map_or(true, |b| b.widget_name() != row.widget_name()) {
            let l = gtk::Label::builder().label(row.widget_name().as_str()).xalign(0.0).margin_top(10).margin_bottom(4).margin_start(8).build();
            l.add_css_class("heading");
            row.set_header(Some(&l));
        } else {
            row.set_header(None::<&gtk::Widget>);
        }
    });
    {
        let s = search.clone();
        list.set_filter_func(move |row| {
            let q = s.text().to_lowercase();
            if q.is_empty() { return true; }
            let t: Option<std::ptr::NonNull<String>> = unsafe { row.data::<String>("sc-text") };
            t.map_or(true, |p| unsafe { p.as_ref() }.contains(q.trim()))
        });
        let l = list.clone();
        search.connect_search_changed(move |_| { l.invalidate_filter(); l.invalidate_headers(); });
    }
    root.append(&list);

    let reset_all = gtk::Button::with_label(&i18n::tr("sc_reset_all"));
    reset_all.set_halign(gtk::Align::Start);
    reset_all.set_margin_top(6);
    {
        let (c, r) = (cfg.clone(), refresh);
        reset_all.connect_clicked(move |_| {
            c.borrow_mut().shortcuts.clear();
            c.borrow().save();
            if let Some(a) = app() { apply(&a); }
            r();
        });
    }
    root.append(&reset_all);
    root
}
