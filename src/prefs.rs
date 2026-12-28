// Janela de preferências: categorias (lista com ícones) à esquerda, páginas à direita.
use crate::{archive, i18n, icons, menuprefs, prefs_corners, prefs_extra, prefs_panel, shortcuts, settings::Settings};
use gtk::prelude::*;
use std::{cell::RefCell, path::PathBuf, rc::Rc};

fn templates_dir() -> PathBuf {
    gtk::glib::user_special_dir(gtk::glib::UserDirectory::Templates)
        .unwrap_or_else(|| gtk::glib::home_dir().join("Modelos"))
}

fn refresh_templates_list(lb: &gtk::ListBox) {
    while let Some(ch) = lb.first_child() {
        lb.remove(&ch);
    }
    let dir = templates_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .ok()
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    for p in entries {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let row = gtk::ListBoxRow::new();
        let lbl = gtk::Label::builder().label(&name).xalign(0.0).margin_start(8).margin_end(8).margin_top(4).margin_bottom(4).build();
        row.set_child(Some(&lbl));
        unsafe { row.set_data("tpl_path", p); }
        lb.append(&row);
    }
}


type Cfg = Rc<RefCell<Settings>>;

thread_local! { static WANT: RefCell<Option<String>> = const { RefCell::new(None) }; }

// Pede que a próxima janela de preferências abra numa categoria (ex.: "shortcuts", vinda de Ajuda ▸ Atalhos).
pub fn request_category(id: &str) { WANT.with(|w| *w.borrow_mut() = Some(id.to_string())); }

// Página rolável com título; devolve (widget da página, caixa de conteúdo).
fn make_page(title: &str) -> (gtk::ScrolledWindow, gtk::Box) {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
        .margin_start(20).margin_end(20).margin_top(16).margin_bottom(16).build();
    let t = gtk::Label::builder().label(title).xalign(0.0).margin_bottom(6).build();
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrFloat::new_scale(1.35));
    attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    t.set_attributes(Some(&attrs));
    b.append(&t);
    let sc = gtk::ScrolledWindow::builder().vexpand(true).hexpand(true).hscrollbar_policy(gtk::PolicyType::Never).child(&b).build();
    (sc, b)
}

fn section(container: &gtk::Box, title: &str) {
    let l = gtk::Label::builder().label(title).xalign(0.0).margin_top(8).build();
    l.add_css_class("heading");
    container.append(&l);
}

// Caixa de seleção que grava na configuração. `apply` roda depois de salvar (pode ser vazio).
fn option(container: &gtk::Box, cfg: &Cfg, label: &str, get: fn(&Settings) -> bool, set: fn(&mut Settings, bool), apply: Option<Rc<dyn Fn()>>) {
    let chk = gtk::CheckButton::with_label(label);
    chk.set_active(get(&cfg.borrow()));
    let c = cfg.clone();
    chk.connect_toggled(move |b| {
        { let mut d = c.borrow_mut(); set(&mut d, b.is_active()); d.save(); }
        if let Some(f) = &apply { f(); }
    });
    container.append(&chk);
}

// Grupo de rádios que grava uma escolha (texto) na configuração.
fn radio_group(container: &gtk::Box, cfg: &Cfg, opts: &[(&str, &str)], get: fn(&Settings) -> String, set: fn(&mut Settings, String)) {
    let cur = get(&cfg.borrow());
    let mut first: Option<gtk::CheckButton> = None;
    for (label, value) in opts {
        let chk = gtk::CheckButton::with_label(label);
        if let Some(f) = &first { chk.set_group(Some(f)); } else { first = Some(chk.clone()); }
        chk.set_active(cur == *value);
        let (c, v) = (cfg.clone(), value.to_string());
        chk.connect_toggled(move |b| {
            if b.is_active() { let mut d = c.borrow_mut(); set(&mut d, v.clone()); d.save(); }
        });
        container.append(&chk);
    }
}

pub fn open(
    parent: &impl IsA<gtk::Window>,
    on_refresh: Rc<dyn Fn()>,
    on_icons: Rc<dyn Fn()>,
    on_menu: Rc<dyn Fn()>,
) {
    let cfg: Cfg = Rc::new(RefCell::new(Settings::load()));
    let win = gtk::Window::builder().transient_for(parent.as_ref()).modal(true)
        .title(&i18n::tr("prefs_title")).default_width(900).default_height(620).build();

    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    let nav = gtk::ListBox::new();
    nav.add_css_class("navigation-sidebar");
    let mut ids: Vec<&'static str> = vec![];
    let mut add_cat = |id: &'static str, names: &[&str], title: &str, page: &gtk::Widget| {
        stack.add_named(page, Some(id));
        let row = gtk::ListBoxRow::new();
        let b = gtk::Box::builder().spacing(10).margin_top(6).margin_bottom(6).margin_start(8).margin_end(10).build();
        let img = gtk::Image::from_gicon(&icons::themed(names, true));
        img.set_pixel_size(16);
        b.append(&img);
        b.append(&gtk::Label::builder().label(title).xalign(0.0).build());
        row.set_child(Some(&b));
        nav.append(&row);
        ids.push(id);
    };

    // Geral
    let (p, b) = make_page(&i18n::tr("cat_general"));
    section(&b, &i18n::tr("heading_navigation"));
    {
        // um clique ou dois para abrir (rádios, como no Nemo; grava no mesmo single_click_open)
        let single = gtk::CheckButton::with_label(&i18n::tr("pref_click_single"));
        let double = gtk::CheckButton::with_label(&i18n::tr("pref_click_double"));
        double.set_group(Some(&single));
        if cfg.borrow().single_click_open { single.set_active(true); } else { double.set_active(true); }
        let c = cfg.clone();
        single.connect_toggled(move |b| { let mut d = c.borrow_mut(); d.single_click_open = b.is_active(); d.save(); });
        b.append(&single);
        b.append(&double);
    }
    option(&b, &cfg, &i18n::tr("pref_double_click_blank_home"), |s| s.double_click_blank_home, |s, v| s.double_click_blank_home = v, None);
    option(&b, &cfg, &i18n::tr("pref_open_folder_new_window"), |s| s.open_folder_new_window, |s, v| s.open_folder_new_window = v, None);
    option(&b, &cfg, &i18n::tr("open_last_folder"), |s| s.start_in_last_folder, |s, v| s.start_in_last_folder = v, None);
    {
        // Abrir na pasta selecionada: ao marcar, aparece o caminho (digitável) com botão para navegar até a pasta
        let chk = gtk::CheckButton::with_label(&i18n::tr("open_selected_folder"));
        chk.set_active(cfg.borrow().start_in_selected_folder);
        let row = gtk::Box::builder().spacing(8).margin_start(28).build();
        let entry = gtk::Entry::builder().hexpand(true).placeholder_text(i18n::tr("open_selected_folder_hint")).build();
        entry.set_text(&cfg.borrow().start_folder);
        let pick = gtk::Button::new();
        pick.set_child(Some(&gtk::Image::from_gicon(&icons::themed(&["folder-open-symbolic", "folder-symbolic"], true))));
        pick.set_tooltip_text(Some(&i18n::tr("choose_folder")));
        row.append(&entry);
        row.append(&pick);
        row.set_visible(chk.is_active());
        {
            let (c, r) = (cfg.clone(), row.clone());
            chk.connect_toggled(move |b| {
                { let mut d = c.borrow_mut(); d.start_in_selected_folder = b.is_active(); d.save(); }
                r.set_visible(b.is_active());
            });
        }
        {
            let c = cfg.clone();
            entry.connect_changed(move |e| { let mut d = c.borrow_mut(); d.start_folder = e.text().trim().to_string(); d.save(); });
        }
        {
            let (e, w) = (entry.clone(), win.clone());
            pick.connect_clicked(move |_| {
                let dlg = gtk::FileDialog::builder().title(i18n::tr("choose_folder")).modal(true).build();
                let cur = e.text().trim().to_string();
                if std::path::Path::new(&cur).is_dir() { dlg.set_initial_folder(Some(&gtk::gio::File::for_path(&cur))); }
                let e2 = e.clone();
                dlg.select_folder(Some(&w), gtk::gio::Cancellable::NONE, move |res| {
                    if let Ok(f) = res { if let Some(p) = f.path() { e2.set_text(&p.to_string_lossy()); } }
                });
            });
        }
        b.append(&chk);
        b.append(&row);
    }
    section(&b, &i18n::tr("heading_behavior"));
    option(&b, &cfg, &i18n::tr("pref_rename_double_click_name"), |s| s.rename_on_double_click_name, |s, v| s.rename_on_double_click_name = v, None);
    option(&b, &cfg, &i18n::tr("pref_ignore_folder_views"), |s| !s.remember_folder_views, |s, v| s.remember_folder_views = !v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_disable_file_queue"), |s| s.disable_file_queue, |s, v| s.disable_file_queue = v, None);
    option(&b, &cfg, &i18n::tr("pref_always_dual_pane"), |s| s.always_dual_pane, |s, v| s.always_dual_pane = v, None);
    option(&b, &cfg, &i18n::tr("pref_restore_tabs"), |s| s.restore_tabs, |s, v| s.restore_tabs = v, None);
    option(&b, &cfg, &i18n::tr("pref_expand_rows_drag"), |s| s.expand_rows_on_drag, |s, v| s.expand_rows_on_drag = v, None);
    option(&b, &cfg, &i18n::tr("hidden_last"), |s| s.hidden_last, |s, v| s.hidden_last = v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_folders_first"), |s| s.folders_first, |s, v| s.folders_first = v, None);
    {
        // Padrão do nome da cópia: mostra o padrão localizado; voltar a ele (ou apagar) grava vazio,
        // que segue o idioma. Texto diferente é do usuário e vale em qualquer idioma.
        let row = gtk::Box::builder().spacing(8).margin_top(4).build();
        row.append(&gtk::Label::builder().label(i18n::tr("pref_copy_name_pattern")).xalign(0.0).build());
        let entry = gtk::Entry::builder().width_chars(24).build();
        let localized = i18n::tr("copy_name_pattern_default");
        let custom = cfg.borrow().copy_name_pattern.clone();
        entry.set_text(if custom.trim().is_empty() { &localized } else { &custom });
        let c = cfg.clone();
        entry.connect_changed(move |e| {
            let text = e.text().to_string();
            let mut d = c.borrow_mut();
            d.copy_name_pattern = if text.trim().is_empty() || text == localized { String::new() } else { text };
            d.save();
        });
        row.append(&entry);
        b.append(&row);
        let hint = gtk::Label::builder().label(i18n::tr("pref_copy_name_pattern_hint")).xalign(0.0).wrap(true).build();
        hint.add_css_class("dim-label");
        b.append(&hint);
    }
    section(&b, &i18n::tr("heading_exec_text"));
    radio_group(&b, &cfg, &[
        (&i18n::tr("pref_exec_run"), "run"),
        (&i18n::tr("pref_exec_view"), "view"),
        (&i18n::tr("pref_exec_ask"), "ask"),
    ], |s| s.exec_text_action.clone(), |s, v| s.exec_text_action = v);
    section(&b, &i18n::tr("heading_trash"));
    option(&b, &cfg, &i18n::tr("pref_confirm_trash"), |s| s.confirm_trash, |s, v| s.confirm_trash = v, None);
    option(&b, &cfg, &i18n::tr("pref_confirm_delete_empty"), |s| s.confirm_delete, |s, v| s.confirm_delete = v, None);
    option(&b, &cfg, &i18n::tr("pref_show_delete_command"), |s| s.show_delete_command, |s, v| s.show_delete_command = v, Some(on_menu.clone()));
    option(&b, &cfg, &i18n::tr("pref_delete_key_bypass"), |s| s.delete_key_bypasses_trash, |s, v| s.delete_key_bypasses_trash = v, None);
    section(&b, &i18n::tr("heading_media"));
    option(&b, &cfg, &i18n::tr("pref_media_automount"), |s| s.media_automount, |s, v| s.media_automount = v, None);
    option(&b, &cfg, &i18n::tr("pref_media_auto_open"), |s| s.media_auto_open, |s, v| s.media_auto_open = v, None);
    option(&b, &cfg, &i18n::tr("pref_media_autorun_ask"), |s| s.media_autorun_ask, |s, v| s.media_autorun_ask = v, None);
    option(&b, &cfg, &i18n::tr("pref_media_close_unmount"), |s| s.media_close_on_unmount, |s, v| s.media_close_on_unmount = v, None);
    option(&b, &cfg, &i18n::tr("pref_media_detect"), |s| s.media_detect_content, |s, v| s.media_detect_content = v, None);
    add_cat("general", &["preferences-system-symbolic"], &i18n::tr("cat_general"), p.upcast_ref());

    // Aparência
    let (p, b) = make_page(&i18n::tr("cat_appearance"));
    option(&b, &cfg, &i18n::tr("pref_own_titlebar"), |s| s.own_titlebar_wayland, |s, v| s.own_titlebar_wayland = v, None);
    { let hint = gtk::Label::builder().label(i18n::tr("pref_own_titlebar_hint")).xalign(0.0).wrap(true).build();
      hint.add_css_class("dim-label"); b.append(&hint); }
    section(&b, &i18n::tr("heading_theme"));
    b.append(&prefs_extra::theme_selector(&cfg));
    section(&b, &i18n::tr("heading_icons"));
    {
        let (c, ic) = (cfg.clone(), on_icons.clone());
        let sync = move || { let d = c.borrow(); icons::set_symbolic(d.symbolic_buttons, d.symbolic_sidebar); };
        let s1 = sync.clone();
        option(&b, &cfg, &i18n::tr("symbolic_sidebar"), |s| s.symbolic_sidebar, |s, v| s.symbolic_sidebar = v,
            Some(Rc::new({ let ic = ic.clone(); move || { s1(); ic(); } })));
        option(&b, &cfg, &i18n::tr("symbolic_buttons"), |s| s.symbolic_buttons, |s, v| s.symbolic_buttons = v,
            Some(Rc::new(move || { sync(); ic(); })));
    }
    // ícones do menu de contexto: simbólicos, ou nenhum (o "nenhum" vale mais que o "simbólico")
    {
        let mode = cfg.borrow().context_icons.clone();
        let sym = gtk::CheckButton::with_label(&i18n::tr("ctx_icons_symbolic"));
        let off = gtk::CheckButton::with_label(&i18n::tr("ctx_icons_off"));
        sym.set_active(mode == "symbolic");
        off.set_active(mode == "off");
        sym.set_sensitive(mode != "off");
        let apply = {
            let (c, s, o) = (cfg.clone(), sym.clone(), off.clone());
            Rc::new(move || {
                s.set_sensitive(!o.is_active());
                let mut d = c.borrow_mut();
                d.context_icons = if o.is_active() { "off" } else if s.is_active() { "symbolic" } else { "color" }.to_string();
                d.save();
                crate::menu::apply_cfg(&d);
            })
        };
        { let a = apply.clone(); sym.connect_toggled(move |_| a()); }
        off.connect_toggled(move |_| apply());
        b.append(&sym);
        b.append(&off);
    }
    option(&b, &cfg, &i18n::tr("pref_hue_rainbow"), |s| s.hue_rainbow, |s, v| s.hue_rainbow = v, Some(on_refresh.clone()));
    section(&b, &i18n::tr("heading_text_style"));
    b.append(&crate::textstyle::section(&cfg, &b));
    section(&b, &i18n::tr("heading_corners"));
    b.append(&prefs_corners::section(&cfg));
    section(&b, &i18n::tr("heading_window"));
    option(&b, &cfg, &i18n::tr("pref_notification_sounds"), |s| s.notification_sounds, |s, v| s.notification_sounds = v, None);
    option(&b, &cfg, &i18n::tr("pref_show_menubar"), |s| s.show_menubar, |s, v| s.show_menubar = v, Some(on_refresh.clone()));
    add_cat("appearance", &["preferences-desktop-theme-symbolic", "applications-graphics-symbolic"], &i18n::tr("cat_appearance"), p.upcast_ref());

    // Exibir: tamanho padrão de cada tipo de visualização, memória por pasta e colunas da lista
    let (p, b) = make_page(&i18n::tr("cat_view"));
    option(&b, &cfg, &i18n::tr("remember_views"), |s| s.remember_folder_views, |s, v| s.remember_folder_views = v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_text_beside_icons"), |s| s.text_beside_icons, |s, v| s.text_beside_icons = v, Some(on_refresh.clone()));
    let hint = gtk::Label::builder().label(i18n::tr("view_zoom_hint")).xalign(0.0).wrap(true).build();
    hint.add_css_class("dim-label");
    b.append(&hint);
    section(&b, &i18n::tr("heading_default_zoom"));
    for (key, kind) in [("zoom_icons_label", 0u8), ("zoom_compact_label", 1), ("zoom_list_label", 2)] {
        let row = gtk::Box::builder().spacing(10).build();
        let name = gtk::Label::builder().label(i18n::tr(key)).xalign(0.0).width_chars(12).build();
        let cur = { let c = cfg.borrow(); match kind { 0 => c.zoom_icons, 1 => c.zoom_compact, _ => c.zoom_list } };
        let adj = gtk::Adjustment::new(cur.clamp(48.0, 192.0), 48.0, 192.0, 4.0, 16.0, 0.0);
        let scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&adj));
        scale.set_hexpand(true);
        scale.set_draw_value(false);
        scale.add_css_class("gv-zoom");
        let px = gtk::Label::builder().width_chars(7).xalign(1.0).build();
        // tamanho real do ícone em cada tipo de visualização
        let px_of = move |z: f64| -> i32 { match kind { 0 => z as i32, 1 => (z * 0.32).clamp(20.0, 48.0) as i32, _ => (z * 0.35).clamp(16.0, 64.0) as i32 } };
        px.set_text(&format!("{} px", px_of(cur)));
        let (c, r, px2) = (cfg.clone(), on_refresh.clone(), px.clone());
        adj.connect_value_changed(move |a| {
            let v = a.value();
            px2.set_text(&format!("{} px", px_of(v)));
            { let mut d = c.borrow_mut(); match kind { 0 => d.zoom_icons = v, 1 => d.zoom_compact = v, _ => d.zoom_list = v } d.save(); }
            r();
        });
        row.append(&name);
        row.append(&scale);
        row.append(&px);
        b.append(&row);
    }
    section(&b, &i18n::tr("heading_cell_size"));
    {
        let hint = gtk::Label::builder().label(i18n::tr("cell_size_hint")).xalign(0.0).wrap(true).build();
        hint.add_css_class("dim-label");
        b.append(&hint);
    }
    // largura e altura da célula de cada modo; 0 = automático (zoom/tema), valor definido vence o tema
    for (title_key, kind) in [("zoom_icons_label", 0u8), ("zoom_compact_label", 1), ("zoom_list_label", 2), ("cell_beside_label", 3)] {
        let sub = gtk::Label::builder().label(i18n::tr(title_key)).xalign(0.0).margin_top(6).build();
        sub.add_css_class("heading");
        b.append(&sub);
        for (label_key, is_height) in [("cell_width", false), ("cell_height", true)] {
            let row = gtk::Box::builder().spacing(10).margin_start(16).build();
            let name = gtk::Label::builder().label(i18n::tr(label_key)).xalign(0.0).width_chars(12).build();
            let cur = { let c = cfg.borrow(); match (kind, is_height) {
                (0, false) => c.cell_w_icons, (0, true) => c.cell_h_icons,
                (1, false) => c.cell_w_compact, (1, true) => c.cell_h_compact,
                (2, false) => c.cell_w_list, (2, true) => c.cell_h_list,
                (_, false) => c.cell_w_beside, (_, true) => c.cell_h_beside,
            } };
            let max = if is_height { 360.0 } else { 480.0 };
            let adj = gtk::Adjustment::new(cur as f64, 0.0, max, 4.0, 20.0, 0.0);
            let scale = gtk::Scale::new(gtk::Orientation::Horizontal, Some(&adj));
            scale.set_hexpand(true);
            scale.set_draw_value(false);
            scale.add_css_class("gv-zoom");
            let min = if is_height { 40 } else { 64 };
            let val = gtk::Label::builder().width_chars(12).xalign(1.0).build();
            let show = { let val = val.clone(); move |v: i32| {
                val.set_text(&if v >= min { format!("{v} px") } else { i18n::tr("cell_auto") });
            } };
            show(cur);
            let (c, r) = (cfg.clone(), on_refresh.clone());
            adj.connect_value_changed(move |a| {
                let mut v = a.value() as i32;
                if v > 0 && v < min { v = 0; a.set_value(0.0); }
                show(v);
                { let mut d = c.borrow_mut(); match (kind, is_height) {
                    (0, false) => d.cell_w_icons = v, (0, true) => d.cell_h_icons = v,
                    (1, false) => d.cell_w_compact = v, (1, true) => d.cell_h_compact = v,
                    (2, false) => d.cell_w_list = v, (2, true) => d.cell_h_list = v,
                    (_, false) => d.cell_w_beside = v, (_, true) => d.cell_h_beside = v,
                } d.save(); }
                r();
            });
            row.append(&name);
            row.append(&scale);
            row.append(&val);
            b.append(&row);
        }
    }
    section(&b, &i18n::tr("heading_list_columns"));
    option(&b, &cfg, &i18n::tr("pref_col_size"), |s| s.show_col_size, |s, v| s.show_col_size = v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_col_modified"), |s| s.show_col_modified, |s, v| s.show_col_modified = v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_col_type"), |s| s.show_col_type, |s, v| s.show_col_type = v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_col_perms"), |s| s.show_col_perms, |s, v| s.show_col_perms = v, Some(on_refresh.clone()));
    add_cat("view", &["view-grid-symbolic", "view-list-symbolic"], &i18n::tr("cat_view"), p.upcast_ref());

    // Barra de ferramentas
    let (p, b) = make_page(&i18n::tr("cat_toolbar"));
    let tb_items: &[(&str, &str, &[&str])] = &[
        ("go-previous", "tb_back", &["go-previous-symbolic"]),
        ("go-next", "tb_forward", &["go-next-symbolic"]),
        ("go-up", "tb_up", &["go-up-symbolic"]),
        ("refresh", "tb_refresh", &["view-refresh-symbolic"]),
        ("computer", "tb_computer", &["computer-symbolic", "drive-harddisk-symbolic"]),
        ("home", "tb_home", &["user-home-symbolic", "go-home-symbolic"]),
        ("toggle-location", "tb_location", &["edit-symbolic", "folder-symbolic"]),
        ("open-terminal", "tb_terminal", &["utilities-terminal-symbolic", "terminal-symbolic"]),
        ("new-folder", "tb_new_folder", &["folder-new-symbolic"]),
        ("search", "tb_search", &["system-search-symbolic", "edit-find-symbolic"]),
        ("view-grid", "tb_view_grid", &["view-grid-symbolic", "view-list-symbolic"]),
        ("view-list", "tb_view_list", &["view-list-symbolic"]),
        ("view-compact", "tb_view_compact", &["view-compact-symbolic", "view-list-symbolic"]),
        ("thumbnails", "tb_thumbnails", &["image-x-generic-symbolic", "folder-pictures-symbolic"]),
        ("split", "tb_split", &["view-dual-symbolic", "view-paged-symbolic"]),
    ];
    for (id, key, ic_names) in tb_items {
        let row = gtk::Box::builder().spacing(8).build();
        let img = gtk::Image::from_gicon(&icons::themed(ic_names, false));
        img.set_pixel_size(16);
        let chk = gtk::CheckButton::with_label(&i18n::tr(key));
        chk.set_active(!cfg.borrow().toolbar_hidden.iter().any(|x| x == id));
        let (c, r, k) = (cfg.clone(), on_refresh.clone(), id.to_string());
        chk.connect_toggled(move |b| {
            { let mut d = c.borrow_mut();
              if b.is_active() { d.toolbar_hidden.retain(|x| x != &k); } else if !d.toolbar_hidden.contains(&k) { d.toolbar_hidden.push(k.clone()); }
              d.save(); }
            r();
        });
        row.append(&img);
        row.append(&chk);
        b.append(&row);
    }
    {
        let hint = gtk::Label::builder().label(i18n::tr("tb_drag_hint")).xalign(0.0).wrap(true).margin_top(8).build();
        hint.add_css_class("dim-label");
        b.append(&hint);
        let reset = gtk::Button::with_label(&i18n::tr("tb_reset_layout"));
        reset.set_halign(gtk::Align::Start);
        let (c, r) = (cfg.clone(), on_refresh.clone());
        reset.connect_clicked(move |_| { { let mut d = c.borrow_mut(); d.toolbar_left.clear(); d.toolbar_right.clear(); d.save(); } r(); });
        b.append(&reset);
    }
    add_cat("toolbar", &["configure-toolbars-symbolic", "view-list-symbolic"], &i18n::tr("cat_toolbar"), p.upcast_ref());

    // Modelos
    let (p, b) = make_page(&i18n::tr("cat_templates"));
    let tpl_list = gtk::ListBox::new();
    tpl_list.add_css_class("boxed-list");
    refresh_templates_list(&tpl_list);
    b.append(&gtk::ScrolledWindow::builder().child(&tpl_list).vexpand(true).min_content_height(220).build());
    let tpl_bar = gtk::Box::builder().spacing(8).build();
    let b_new = gtk::Button::with_label(&i18n::tr("tpl_new"));
    let b_rm = gtk::Button::with_label(&i18n::tr("tpl_remove"));
    let b_ren = gtk::Button::with_label(&i18n::tr("tpl_rename"));
    let b_edit = gtk::Button::with_label(&i18n::tr("tpl_edit"));
    let spacer = gtk::Box::builder().hexpand(true).build();
    let b_dir = gtk::Button::new();
    b_dir.set_child(Some(&gtk::Image::from_gicon(&icons::themed(&["folder-open-symbolic", "folder-symbolic"], true))));
    b_dir.set_tooltip_text(Some(&i18n::tr("tpl_open_folder")));
    let selected_path = |lb: &gtk::ListBox| lb.selected_row().and_then(|row| unsafe { row.data::<PathBuf>("tpl_path") }.map(|ptr| unsafe { ptr.as_ref() }.clone()));
    {
        let lb = tpl_list.clone();
        b_new.connect_clicked(move |_| {
            let dir = templates_dir();
            let _ = std::fs::create_dir_all(&dir);
            let base = i18n::tr("tpl_new_name");
            let mut p = dir.join(format!("{base}.txt"));
            let mut n = 1u32;
            while p.exists() { p = dir.join(format!("{base} {n}.txt")); n += 1; }
            let _ = std::fs::write(&p, "");
            refresh_templates_list(&lb);
        });
    }
    { let lb = tpl_list.clone(); b_rm.connect_clicked(move |_| { if let Some(p) = selected_path(&lb) { let _ = std::fs::remove_file(p); refresh_templates_list(&lb); } }); }
    {
        let (lb, w) = (tpl_list.clone(), win.clone());
        b_ren.connect_clicked(move |_| {
            let Some(p) = selected_path(&lb) else { return };
            let cur = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let dlg = gtk::Window::builder().transient_for(&w).modal(true).title(i18n::tr("tpl_rename_title")).default_width(320).build();
            let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).build();
            let ent = gtk::Entry::builder().text(&cur).build();
            let ok = gtk::Button::with_label(&i18n::tr("ok"));
            bx.append(&ent);
            bx.append(&ok);
            dlg.set_child(Some(&bx));
            let (d, lb2) = (dlg.clone(), lb.clone());
            ok.connect_clicked(move |_| {
                let nn = ent.text().trim().to_string();
                if !nn.is_empty() { if let Some(parent) = p.parent() { let _ = std::fs::rename(&p, parent.join(nn)); refresh_templates_list(&lb2); } }
                d.close();
            });
            dlg.present();
        });
    }
    {
        let lb = tpl_list.clone();
        b_edit.connect_clicked(move |_| {
            if let Some(p) = selected_path(&lb) { let _ = gtk::gio::AppInfo::launch_default_for_uri(&gtk::gio::File::for_path(p).uri(), gtk::gio::AppLaunchContext::NONE); }
        });
    }
    b_dir.connect_clicked(|_| {
        let dir = templates_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = gtk::gio::AppInfo::launch_default_for_uri(&gtk::gio::File::for_path(dir).uri(), gtk::gio::AppLaunchContext::NONE);
    });
    for w in [b_new.upcast_ref::<gtk::Widget>(), b_rm.upcast_ref(), b_ren.upcast_ref(), b_edit.upcast_ref(), spacer.upcast_ref(), b_dir.upcast_ref()] { tpl_bar.append(w); }
    b.append(&tpl_bar);
    add_cat("templates", &["document-new-symbolic", "text-x-generic-symbolic"], &i18n::tr("cat_templates"), p.upcast_ref());

    // Miniaturas
    let (p, b) = make_page(&i18n::tr("cat_thumbs"));
    option(&b, &cfg, &i18n::tr("pref_gen_thumbs"), |s| s.show_thumbnails, |s, v| s.show_thumbnails = v, Some(on_refresh.clone()));
    option(&b, &cfg, &i18n::tr("pref_count_items"), |s| s.count_folder_items, |s, v| s.count_folder_items = v, Some(on_refresh.clone()));
    {
        let row = gtk::Box::builder().spacing(8).build();
        row.append(&gtk::Label::new(Some(&i18n::tr("pref_max_thumb"))));
        let spin = gtk::SpinButton::with_range(1.0, 512.0, 1.0);
        spin.set_value(cfg.borrow().max_thumb_mb as f64);
        let c = cfg.clone();
        spin.connect_value_changed(move |s| { let mut d = c.borrow_mut(); d.max_thumb_mb = s.value() as u32; d.save(); });
        row.append(&spin);
        b.append(&row);
    }
    section(&b, &i18n::tr("heading_mosaic"));
    b.append(&prefs_extra::mosaic_editor(&cfg, on_refresh.clone()));
    add_cat("thumbs", &["image-x-generic-symbolic", "folder-pictures-symbolic"], &i18n::tr("cat_thumbs"), p.upcast_ref());

    // Menu de contexto
    let menu_page = menuprefs::page(cfg.clone(), &win, on_menu);
    for set in [gtk::Widget::set_margin_start, gtk::Widget::set_margin_end, gtk::Widget::set_margin_top, gtk::Widget::set_margin_bottom] { set(menu_page.upcast_ref(), 16); }
    add_cat("menu", &["view-more-symbolic", "emblem-system-symbolic"], &i18n::tr("cat_menu"), menu_page.upcast_ref());

    // Marcadores e favoritos
    let (p, b) = make_page(&i18n::tr("bookmarks_favorites"));
    b.append(&prefs_extra::bookmarks_page(win.upcast_ref(), on_icons.clone()));
    section(&b, &i18n::tr("category_removal"));
    {
        // o que fazer ao remover uma categoria da lateral (a janela de pergunta pode gravar "sempre remover/mover")
        let opts = [i18n::tr("category_remove_ask"), i18n::tr("category_remove_delete"), i18n::tr("category_remove_move")];
        let refs: Vec<&str> = opts.iter().map(|s| s.as_str()).collect();
        let dd = gtk::DropDown::from_strings(&refs);
        dd.set_selected(match cfg.borrow().category_remove_action.as_str() { "delete" => 1, "move" => 2, _ => 0 });
        let c = cfg.clone();
        dd.connect_selected_notify(move |d| {
            let mut s = c.borrow_mut();
            s.category_remove_action = ["ask", "delete", "move"][d.selected().min(2) as usize].to_string();
            s.save();
        });
        dd.set_halign(gtk::Align::Start);
        b.append(&dd);
    }
    add_cat("bookmarks", &["user-bookmarks-symbolic", "starred-symbolic"], &i18n::tr("bookmarks_favorites"), p.upcast_ref());

    // Painel (menu do ícone do aplicativo)
    let panel_page = prefs_panel::page(&cfg, win.upcast_ref());
    for set in [gtk::Widget::set_margin_start, gtk::Widget::set_margin_end, gtk::Widget::set_margin_top, gtk::Widget::set_margin_bottom] { set(panel_page.upcast_ref(), 16); }
    add_cat("panel", &["view-pin-symbolic", "preferences-desktop-symbolic"], &i18n::tr("cat_panel"), panel_page.upcast_ref());

    // Compactar
    let arc_page = archive::prefs_page(&cfg);
    for set in [gtk::Widget::set_margin_start, gtk::Widget::set_margin_end, gtk::Widget::set_margin_top, gtk::Widget::set_margin_bottom] { set(arc_page.upcast_ref(), 16); }
    add_cat("archives", &["package-x-generic-symbolic"], &i18n::tr("cat_archives"), arc_page.upcast_ref());

    // Atalhos de teclado
    let (p, b) = make_page(&i18n::tr("cat_shortcuts"));
    b.append(&shortcuts::page(&cfg, win.upcast_ref()));
    add_cat("shortcuts", &["input-keyboard-symbolic", "preferences-desktop-keyboard-shortcuts-symbolic"], &i18n::tr("cat_shortcuts"), p.upcast_ref());

    // Idiomas
    let (p, b) = make_page(&i18n::tr("lang_heading"));
    b.append(&prefs_extra::languages_page(&cfg, win.upcast_ref()));
    add_cat("languages", &["preferences-desktop-locale-symbolic", "accessories-dictionary-symbolic"], &i18n::tr("cat_languages"), p.upcast_ref());

    // Plugins
    let plug_page = crate::prefs_plugins::page(cfg.clone(), win.upcast_ref(), on_refresh.clone());
    for set in [gtk::Widget::set_margin_start, gtk::Widget::set_margin_end, gtk::Widget::set_margin_top, gtk::Widget::set_margin_bottom] { set(plug_page.upcast_ref(), 16); }
    add_cat("plugins", &["application-x-addon-symbolic", "extension-symbolic"], &i18n::tr("cat_plugins"), plug_page.upcast_ref());

    {
        let (st, ids) = (stack.clone(), ids.clone());
        nav.connect_row_selected(move |_, row| {
            if let Some(i) = row.map(|r| r.index() as usize) { if let Some(id) = ids.get(i) { st.set_visible_child_name(id); } }
        });
    }
    let first = WANT.with(|w| w.borrow_mut().take()).and_then(|id| ids.iter().position(|x| *x == id)).unwrap_or(0);
    nav.select_row(nav.row_at_index(first as i32).as_ref());

    let side = gtk::ScrolledWindow::builder().child(&nav).width_request(210).vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never).build();
    side.add_css_class("view");
    let body = gtk::Box::builder().spacing(10).vexpand(true).build();
    body.append(&side);
    body.append(&stack);

    let footer = gtk::Box::builder().halign(gtk::Align::End).build();
    let close_btn = gtk::Button::with_label(&i18n::tr("close"));
    { let w = win.clone(); close_btn.connect_clicked(move |_| w.close()); }
    footer.append(&close_btn);

    let outer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12)
        .margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).build();
    outer.append(&body);
    outer.append(&footer);
    win.set_child(Some(&outer));
    win.present();
}
