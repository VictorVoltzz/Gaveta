// Menu superior do Gaveta, com a mesma estrutura do Nemo (Arquivo, Editar, Exibir, Ir, Marcadores, Ajuda) e
// ícones nas ações. O GtkPopoverMenuBar do GTK4 não mostra ícones em itens com texto, então a barra é feita de
// botões que abrem o mesmo popover do menu de contexto (`ctxmenu`). O conteúdo é montado a cada abertura, para
// refletir a seleção, as marcas e a lista de marcadores. Os atalhos mostrados vêm de `shortcuts`.
use crate::{ctxmenu::{self, Entry}, i18n::tr, menu::icon_for};
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

// O que o menu precisa saber da janela naquele instante.
#[derive(Default, Clone)]
pub struct State {
    pub count: usize,                 // itens selecionados
    pub dirs: usize,                  // quantos deles são pastas
    pub links: usize,                 // quantos são links simbólicos
    pub content_type: Option<String>, // tipo do primeiro item (para "Abrir com")
    pub split: bool,                  // visão dividida ligada
    pub clipboard: bool,              // há algo recortado/copiado para colar
    pub paths: Vec<std::path::PathBuf>, // itens selecionados (para o menu Plugins)
    pub folder: Option<std::path::PathBuf>, // pasta aberta
    pub undo_label: Option<String>, // descrição da operação a desfazer, se houver
    pub redo_label: Option<String>,
}

pub struct Hooks {
    pub state: Rc<dyn Fn() -> State>,
    pub checked: Rc<dyn Fn(&str) -> bool>, // "hidden", "thumbs", "sidebar", "tree", "menubar", "statusbar", "split", "preview", "view:grid|list|compact"
}

fn e(label: &str, action: &str, icons: &[&str]) -> Entry { Entry::new(tr(label), icon_for(icons), action) }

fn chk(label: &str, action: &str, on: bool) -> Entry { Entry::new(tr(label), None, action).checked(on) }

// "Criar novo documento ▸": documento vazio + os modelos da pasta Modelos (usado no menu superior e no de contexto)
pub fn new_document_entry() -> Entry {
    let mut docs = vec![e("mn_empty_doc", "win.new-from-template", &["text-x-generic"]).with_target(String::new().to_variant())];
    let tdir = glib::user_special_dir(glib::UserDirectory::Templates).unwrap_or_else(|| glib::home_dir().join("Modelos"));
    let mut tpls: Vec<std::path::PathBuf> = std::fs::read_dir(&tdir).ok().map(|rd| rd.flatten().map(|x| x.path()).filter(|p| p.is_file()).collect()).unwrap_or_default();
    tpls.sort();
    for p in tpls {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (ct, _) = gio::content_type_guess(Some(&p), &[]);
        let icon = icon_for(&["text-x-generic"]).map(|_| gio::content_type_get_icon(&ct));
        docs.push(Entry::new(name, icon, "win.new-from-template").with_target(p.to_string_lossy().to_string().to_variant()));
    }
    Entry::submenu(tr("new_document"), icon_for(&["document-new"]), docs)
}

fn menu_file(h: &Hooks) -> Vec<Vec<Entry>> {
    let s = (h.state)();
    let any = s.count > 0;
    let all_dirs = any && s.dirs == s.count;
    let files_only = any && s.dirs == 0;

    let docs = new_document_entry();

    // Abrir com ▸
    let open_with = if files_only {
        let ct = s.content_type.clone().unwrap_or_default();
        let def = crate::openwith::default_app(&ct);
        let def_id = def.as_ref().and_then(|a| a.id()).map(|x| x.to_string());
        let mut apps = crate::openwith::recommended(&ct);
        if let Some(d) = def { apps.retain(|a| a.id() != d.id()); apps.insert(0, d); }
        let mut items: Vec<Entry> = apps.iter().filter_map(|a| {
            let id = a.id()?.to_string();
            let mut name = a.display_name().to_string();
            if Some(&id) == def_id.as_ref() { name.push_str(&tr("app_default_suffix")); }
            Some(Entry::new(name, a.icon(), "win.open-with").with_target(id.to_variant()))
        }).collect();
        items.push(e("other_app", "win.open-with-other", &["application-x-executable", "system-run"]));
        Entry::submenu(tr("open_with"), icon_for(&["document-open"]), items)
    } else {
        Entry::submenu(tr("open_with"), icon_for(&["document-open"]), vec![e("other_app", "win.open-with-other", &["application-x-executable"])]).disabled(true)
    };

    vec![
        vec![e("new_tab", "win.new-tab", &["tab-new"]), e("mn_new_window", "win.new-window", &["window-new"])],
        vec![
            e("new_folder", "win.new-folder", &["folder-new"]),
            docs,
        ],
        vec![
            e("open", "win.open", &["document-open"]).disabled(!any),
            open_with,
            e("open_tab", "win.open-tab", &["tab-new"]).disabled(!all_dirs),
            e("mn_open_new_window", "win.open-new-window", &["window-new"]).disabled(!all_dirs),
            e("mn_open_terminal", "win.open-terminal", &["utilities-terminal", "terminal"]),
            e("mn_open_root", "win.open-as-root", &["dialog-password", "security-high"]),
            e("mn_follow_link", "win.follow-link", &["go-jump"]).disabled(s.links != 1 || s.count != 1),
            e("mn_open_containing", "win.open-containing", &["go-jump"]).disabled(s.count != 1),
        ],
        vec![e("mn_connect_server", "win.connect-server", &["network-server", "network-workgroup"])],
        vec![e("properties", "win.props", &["document-properties"])],
        vec![e("close_tab", "win.close-tab", &["window-close"]), e("mn_close_all", "win.close-all", &["application-exit"])],
    ]
}

fn transfer_menu(label: &str, action: &str, split: bool, icon: &str) -> Entry {
    let to = |l: &str, ic: &[&str], dest: &str, off: bool| e(l, action, ic).with_target(dest.to_variant()).disabled(off);
    Entry::submenu(tr(label), icon_for(&[icon]), vec![
        to("mn_other_pane", &["view-dual"], "other", !split),
        to("home", &["user-home", "go-home"], "home", false),
        to("desktop", &["user-desktop"], "desktop", false),
        to("mn_browse", &["document-open", "folder-open"], "browse", false),
    ])
}

fn menu_edit(h: &Hooks) -> Vec<Vec<Entry>> {
    let s = (h.state)();
    let any = s.count > 0;
    vec![
        vec![
            Entry::new(match &s.undo_label { Some(l) => format!("{}: {l}", tr("undo")), None => tr("undo") },
                icon_for(&["edit-undo"]), "win.undo").disabled(s.undo_label.is_none()),
            Entry::new(match &s.redo_label { Some(l) => format!("{}: {l}", tr("redo")), None => tr("redo") },
                icon_for(&["edit-redo"]), "win.redo").disabled(s.redo_label.is_none()),
        ],
        vec![
            e("cut", "win.cut", &["edit-cut"]).disabled(!any),
            e("copy", "win.copy", &["edit-copy"]).disabled(!any),
            e("paste", "win.paste", &["edit-paste"]).disabled(!s.clipboard),
            e("mn_paste_link", "win.paste-link", &["insert-link", "emblem-symbolic-link"]).disabled(!s.clipboard),
            e("mn_paste_into", "win.paste-into", &["edit-paste"]).disabled(!(s.clipboard && s.count == 1 && s.dirs == 1)),
        ],
        vec![
            transfer_menu("copy_to", "win.copy-to-dest", s.split, "edit-copy").disabled(!any),
            transfer_menu("move_to", "win.move-to-dest", s.split, "go-next").disabled(!any),
        ],
        vec![
            e("select_all", "win.select-all", &["edit-select-all"]),
            e("mn_select_pattern", "win.select-pattern", &["edit-select", "edit-find"]),
            e("invert_selection", "win.invert-selection", &["edit-select-all"]),
        ],
        vec![
            e("mn_duplicate", "win.duplicate", &["edit-copy", "document-duplicate"]).disabled(!any),
            e("mn_make_link", "win.make-link", &["insert-link", "emblem-symbolic-link"]).disabled(!any),
            e("rename", "win.rename", &["edit-rename", "document-edit"]).disabled(!any),
        ],
        {
            let mut v = vec![e("trash", "win.trash", &["user-trash"]).disabled(!any)];
            if crate::settings::Settings::load().show_delete_command {
                v.push(e("delete_forever", "win.delete", &["edit-delete"]).disabled(!any));
            }
            v.push(e("mn_empty_trash", "win.empty-trash", &["user-trash-full", "user-trash"]));
            v
        },
        vec![e("prefs", "win.prefs", &["preferences-system", "toolbox"])],
    ]
}

fn menu_view(h: &Hooks) -> Vec<Vec<Entry>> {
    let c = |k: &str| (h.checked)(k);
    let sidebar = Entry::submenu(tr("mn_sidebar"), icon_for(&["sidebar-show"]), vec![
        chk("mn_sidebar_places", "win.sidebar-places", !c("tree")),
        chk("mn_sidebar_tree", "win.sidebar-tree", c("tree")),
        chk("mn_show_sidebar", "win.toggle-sidebar", c("sidebar")),
    ]);
    vec![
        vec![e("refresh", "win.refresh", &["view-refresh"])],
        vec![
            sidebar,
            chk("menu_bar", "win.menubar", c("menubar")),
            chk("mn_statusbar", "win.toggle-statusbar", c("statusbar")),
        ],
        vec![
            chk("mn_extra_pane", "win.split", c("split")),
            chk("mn_preview_pane", "win.toggle-preview", c("preview")),
            e("edit_location", "win.edit-location", &["edit", "document-edit"]),
        ],
        vec![
            chk("mn_show_hidden", "win.toggle-hidden", c("hidden")),
            chk("tb_thumbnails", "win.toggle-thumbnails", c("thumbs")),
            e("mn_reset_view", "win.reset-view", &["view-restore", "edit-undo"]),
        ],
        vec![
            e("zoom_in", "win.zoom-in", &["zoom-in"]),
            e("zoom_out", "win.zoom-out", &["zoom-out"]),
            e("zoom_reset", "win.zoom-reset", &["zoom-original"]),
        ],
        vec![
            chk("view_icons", "win.view-grid", c("view:grid")),
            chk("view_list", "win.view-list", c("view:list")),
            chk("mn_view_compact", "win.view-compact", c("view:compact")),
        ],
        vec![
            crate::sorting::sort_menu(icon_for(&["view-sort-ascending", "view-sort"])),
            crate::sorting::group_menu(icon_for(&["view-list-tree", "view-group", "view-sort"])),
        ],
    ]
}

fn menu_go(h: &Hooks) -> Vec<Vec<Entry>> {
    let s = (h.state)();
    vec![
        vec![
            e("up", "win.up", &["go-up"]),
            e("back", "win.back", &["go-previous"]),
            e("forward", "win.forward", &["go-next"]),
            e("mn_same_location", "win.split-same-location", &["view-dual"]).disabled(!s.split),
            e("mn_switch_pane", "win.split-switch-pane", &["view-dual"]).disabled(!s.split),
        ],
        vec![
            e("home", "win.go-home", &["user-home", "go-home"]),
            e("desktop", "win.go-desktop", &["user-desktop"]),
            e("filesystem", "win.go-root", &["drive-harddisk", "computer"]),
            e("mn_go_templates", "win.go-templates", &["folder-templates", "folder"]),
            e("mn_go_trash", "win.go-trash", &["user-trash"]),
            e("mn_search", "win.find", &["edit-find", "system-search"]),
        ],
    ]
}

fn menu_bookmarks(_: &Hooks) -> Vec<Vec<Entry>> {
    let mut list = vec![];
    for bm in crate::bookmarks::BookmarksData::load().bookmarks.iter().filter(|b| b.enabled) {
        let lbl = if bm.label.is_empty() {
            std::path::Path::new(&bm.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| bm.path.clone())
        } else { bm.label.clone() };
        list.push(Entry::new(lbl, icon_for(&["folder"]), "win.open-path").with_target(bm.path.to_variant()));
    }
    vec![
        vec![e("add_bookmark", "win.add-bookmark", &["bookmark-new"]), e("edit_bookmarks", "win.edit-bookmarks", &["user-bookmarks", "bookmarks"])],
        list,
    ]
}

fn menu_help(_: &Hooks) -> Vec<Vec<Entry>> {
    vec![vec![e("mn_shortcuts", "win.shortcuts", &["input-keyboard"]), e("about", "win.about", &["help-about", "dialog-information"])]]
}

fn menu_plugins(h: &Hooks) -> Vec<Vec<Entry>> {
    let st = (h.state)();
    crate::plugins::menu_entries(crate::plugins::Place::Menubar, &crate::plugins::Sel::new(st.paths.clone()), st.folder.as_deref(), false)
}

type Builder = fn(&Hooks) -> Vec<Vec<Entry>>;

// A barra: um botão por menu. Com um menu aberto, passar o mouse em outro título troca de menu.
pub fn build(hooks: Hooks) -> gtk::Box {
    let bar = gtk::Box::builder().spacing(2).build();
    let hooks = Rc::new(hooks);
    let pops: Rc<RefCell<Vec<gtk::Popover>>> = Rc::default();
    let menus: [(&str, Builder); 7] = [
        ("menu_file", menu_file), ("menu_edit", menu_edit), ("menu_view", menu_view),
        ("menu_go", menu_go), ("bookmarks", menu_bookmarks), ("menu_plugins", menu_plugins), ("menu_help", menu_help),
    ];
    for (i, (title, builder)) in menus.into_iter().enumerate() {
        let btn = gtk::Button::builder().label(tr(title)).build();
        btn.add_css_class("flat");
        btn.add_css_class("gv-menutitle");
        if title == "menu_plugins" {
            // só aparece quando algum plugin ativo tem item no menu superior
            btn.set_visible(crate::plugins::has_menubar_items());
            let w = btn.downgrade();
            crate::plugins::subscribe(move || { let Some(b) = w.upgrade() else { return false }; b.set_visible(crate::plugins::has_menubar_items()); true });
        }
        let pop = ctxmenu::new_popover(&btn);
        { let p = pop.clone(); btn.connect_destroy(move |_| p.unparent()); }
        pops.borrow_mut().push(pop.clone());
        let open: Rc<dyn Fn()> = {
            let (pop, hooks, pops) = (pop.clone(), hooks.clone(), pops.clone());
            Rc::new(move || {
                for (j, p) in pops.borrow().iter().enumerate() { if j != i { p.popdown(); } }
                ctxmenu::set_sections(&pop, builder(&hooks));
                pop.popup();
            })
        };
        { let o = open.clone(); btn.connect_clicked(move |_| o()); }
        let motion = gtk::EventControllerMotion::new();
        {
            let (pops, o) = (pops.clone(), open);
            motion.connect_enter(move |_, _, _| {
                let other_open = pops.borrow().iter().enumerate().any(|(j, p)| j != i && p.is_visible());
                if other_open { o(); }
            });
        }
        btn.add_controller(motion);
        bar.append(&btn);
    }
    bar
}

// Janela Sobre própria, sem headerbar do GTK: o GtkAboutDialog desenha a própria barra de título e no KDE
// a janela ficava sem as decorações do KWin. Uma GtkWindow comum recebe as decorações do gerenciador.
pub fn show_about(parent: &impl IsA<gtk::Window>) {
    let win = gtk::Window::builder()
        .transient_for(parent.as_ref())
        .modal(true)
        .title("Gaveta")
        .default_width(420)
        .resizable(false)
        .build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
        .margin_start(24).margin_end(24).margin_top(24).margin_bottom(24).build();
    let logo = gtk::Image::from_gicon(&crate::icons::themed(&["system-file-manager"], false));
    logo.set_pixel_size(96);
    logo.set_halign(gtk::Align::Center);
    root.append(&logo);
    let name = gtk::Label::builder().label("Gaveta").halign(gtk::Align::Center).build();
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrFloat::new_scale(1.6));
    attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
    name.set_attributes(Some(&attrs));
    root.append(&name);
    let version = gtk::Label::builder()
        .label(crate::i18n::trf("about_version", &[("v", env!("CARGO_PKG_VERSION"))]))
        .halign(gtk::Align::Center).build();
    version.add_css_class("dim-label");
    root.append(&version);
    let comments = gtk::Label::builder().label(tr("about_comments")).wrap(true)
        .justify(gtk::Justification::Center).halign(gtk::Align::Center).build();
    root.append(&comments);
    let site = gtk::LinkButton::with_label("https://github.com/VictorVoltzz/Gaveta", &tr("about_website"));
    site.set_halign(gtk::Align::Center);
    root.append(&site);
    let close = gtk::Button::with_label(&tr("close"));
    close.set_halign(gtk::Align::End);
    close.set_margin_top(8);
    { let w = win.clone(); close.connect_clicked(move |_| w.close()); }
    root.append(&close);
    win.set_child(Some(&root));
    win.present();
}
