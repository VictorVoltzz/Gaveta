// Página "Menu de contexto" das preferências: lista dos itens do menu (do Gaveta e ações externas) com
// ativar/desativar, ordenação por Nome/Origem, seleção múltipla, "Ativar todos", "Desativar todos",
// "Mostrar na pasta" e "Excluir" (só ações externas; os itens do Gaveta nunca são excluídos).
// Desativar ações no Gaveta não altera o Nemo.
use crate::{actions, i18n, icons, menu, settings::Settings};
use gtk::{gio, glib, prelude::*, subclass::prelude::*};
use std::{cell::{Cell, RefCell}, path::PathBuf, rc::Rc};

mod entry {
    use super::*;

    mod imp {
        use super::*;

        #[derive(Default, glib::Properties)]
        #[properties(wrapper_type = super::Entry)]
        pub struct Entry {
            #[property(get, set)]
            pub enabled: Cell<bool>,
            pub id: RefCell<String>,
            pub name: RefCell<String>,
            pub origin: RefCell<String>,
            pub path: RefCell<Option<PathBuf>>,
            pub icons: RefCell<Vec<String>>,
        }

        #[glib::object_subclass]
        impl ObjectSubclass for Entry {
            const NAME: &'static str = "GavetaMenuEntry";
            type Type = super::Entry;
        }

        #[glib::derived_properties]
        impl ObjectImpl for Entry {}
    }

    glib::wrapper! { pub struct Entry(ObjectSubclass<imp::Entry>); }

    impl Entry {
        pub fn new(id: &str, name: &str, origin: &str, path: Option<PathBuf>, icons: Vec<String>, enabled: bool) -> Self {
            let e: Self = glib::Object::builder().property("enabled", enabled).build();
            let i = e.imp();
            i.id.replace(id.to_string());
            i.name.replace(name.to_string());
            i.origin.replace(origin.to_string());
            i.path.replace(path);
            i.icons.replace(icons);
            e
        }
        pub fn id(&self) -> String { self.imp().id.borrow().clone() }
        pub fn name(&self) -> String { self.imp().name.borrow().clone() }
        pub fn origin(&self) -> String { self.imp().origin.borrow().clone() }
        pub fn path(&self) -> Option<PathBuf> { self.imp().path.borrow().clone() }
        pub fn folder(&self) -> PathBuf { actions::folder_of(self.path().as_deref()) }
        pub fn icons(&self) -> Vec<String> { self.imp().icons.borrow().clone() }
    }
}
use entry::Entry;

fn build_entries(cfg: &Settings) -> Vec<Entry> {
    let off = menu::disabled_set(cfg);
    let mut v: Vec<Entry> = menu::BUILTINS.iter()
        .map(|b| Entry::new(b.id, &i18n::tr(b.label), &i18n::origin("Gaveta"), None, b.icons.iter().map(|s| s.to_string()).collect(), !off.contains(b.id)))
        .collect();
    for a in actions::load(cfg.nemo_compat) {
        v.push(Entry::new(&a.id, &a.name, &i18n::origin(&a.origin), Some(a.path.clone()), a.icon.iter().cloned().collect(), !off.contains(&a.id)));
    }
    v
}

fn key_sorter(f: fn(&Entry) -> String) -> gtk::CustomSorter {
    gtk::CustomSorter::new(move |a, b| {
        let k = |o: &glib::Object| o.downcast_ref::<Entry>().map(|e| f(e).to_lowercase()).unwrap_or_default();
        k(a).cmp(&k(b)).into()
    })
}

pub fn page(cfg: Rc<RefCell<Settings>>, win: &gtk::Window, on_change: Rc<dyn Fn()>) -> gtk::Box {
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).vexpand(true).build();
    let heading = gtk::Label::builder().label(i18n::tr("menu_heading")).xalign(0.0).build();
    heading.add_css_class("heading");
    root.append(&heading);

    // ---- opções gerais ----
    let compat = gtk::CheckButton::with_label(&i18n::tr("nemo_sync"));
    compat.set_active(cfg.borrow().nemo_compat);
    root.append(&compat);
    if !menu::nemo_available() {
        let l = gtk::Label::builder().label(i18n::tr("nemo_missing")).xalign(0.0).wrap(true).build();
        l.add_css_class("dim-label");
        root.append(&l);
    }
    // ---- lista ----
    let store = gio::ListStore::new::<Entry>();
    let apply = gtk::Button::with_label(&i18n::tr("apply"));
    apply.add_css_class("suggested-action");
    apply.set_sensitive(false);
    let fill = {
        let (store, apply) = (store.clone(), apply.clone());
        move |cfg: &Settings| {
            store.remove_all();
            for e in build_entries(cfg) {
                let a = apply.clone();
                e.connect_enabled_notify(move |_| a.set_sensitive(true));
                store.append(&e);
            }
            apply.set_sensitive(false);
        }
    };
    fill(&cfg.borrow());

    let cv = gtk::ColumnView::new(None::<gtk::MultiSelection>);
    let sorted = gtk::SortListModel::new(Some(store.clone()), cv.sorter());
    let sel = gtk::MultiSelection::new(Some(sorted));
    let busy = Rc::new(Cell::new(false));

    let f = gtk::SignalListItemFactory::new();
    {
        let (sel_c, busy_c) = (sel.clone(), busy.clone());
        f.connect_setup(move |_, i| {
            let li = i.downcast_ref::<gtk::ListItem>().unwrap();
            let c = gtk::CheckButton::new();
            c.set_halign(gtk::Align::Center);
            let (lw, sel, busy) = (li.downgrade(), sel_c.clone(), busy_c.clone());
            c.connect_toggled(move |c| {
                if busy.get() { return; }
                let Some(li) = lw.upgrade() else { return };
                if !li.is_selected() { return; }
                busy.set(true);
                let bits = sel.selection();
                for n in 0..bits.size() as u32 {
                    if let Some(e) = sel.item(bits.nth(n)).and_downcast::<Entry>() { e.set_enabled(c.is_active()); }
                }
                busy.set(false);
            });
            li.set_child(Some(&c));
        });
        let busy = busy.clone();
        f.connect_bind(move |_, i| {
            let li = i.downcast_ref::<gtk::ListItem>().unwrap();
            let (Some(e), Some(c)) = (li.item().and_downcast::<Entry>(), li.child().and_downcast::<gtk::CheckButton>()) else { return };
            busy.set(true);
            let b = e.bind_property("enabled", &c, "active").bidirectional().sync_create().build();
            busy.set(false);
            unsafe { c.set_data("binding", b); }
        });
        f.connect_unbind(|_, i| {
            let li = i.downcast_ref::<gtk::ListItem>().unwrap();
            if let Some(c) = li.child() {
                unsafe { if let Some(b) = c.steal_data::<glib::Binding>("binding") { b.unbind(); } }
            }
        });
    }
    // Chave nova ("Ativar" em pt-BR): a cópia antiga do idioma em ~/.local/share/gaveta/languages
    // ainda tem "col_enabled" e mascararia a troca; os outros idiomas usam a chave antiga por ora.
    let col_enable = i18n::tr("col_enable");
    let col_enable = if col_enable == "col_enable" { i18n::tr("col_enabled") } else { col_enable };
    let col_on = gtk::ColumnViewColumn::new(Some(&col_enable), Some(f));
    col_on.set_fixed_width(80);
    col_on.set_sorter(Some(&gtk::CustomSorter::new(|a, b| {
        let k = |o: &glib::Object| o.downcast_ref::<Entry>().map_or(false, |e| e.enabled());
        k(b).cmp(&k(a)).into()
    })));

    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, i| {
        let b = gtk::Box::builder().spacing(8).build();
        b.append(&gtk::Image::builder().pixel_size(18).build());
        b.append(&gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build());
        i.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&b));
    });
    f.connect_bind(|_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        let Some(e) = li.item().and_downcast::<Entry>() else { return };
        let img = li.child().and_then(|c| c.first_child()).and_downcast::<gtk::Image>().unwrap();
        let names: Vec<String> = e.icons().into_iter().filter(|s| !s.trim().is_empty()).collect();
        if names.is_empty() {
            img.set_visible(false);
        } else {
            let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            img.set_from_gicon(&icons::themed_forced(&refs, false));
            img.set_visible(true);
        }
        img.next_sibling().and_downcast::<gtk::Label>().unwrap().set_label(&e.name());
    });
    let col_name = gtk::ColumnViewColumn::new(Some(&i18n::tr("col_name")), Some(f));
    col_name.set_fixed_width(320);
    col_name.set_resizable(true);
    col_name.set_sorter(Some(&key_sorter(|e| e.name())));

    let f = gtk::SignalListItemFactory::new();
    f.connect_setup(|_, i| {
        i.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build()));
    });
    f.connect_bind(|_, i| {
        let li = i.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(e), Some(l)) = (li.item().and_downcast::<Entry>(), li.child().and_downcast::<gtk::Label>()) { l.set_label(&e.origin()); }
    });
    let col_origin = gtk::ColumnViewColumn::new(Some(&i18n::tr("col_origin")), Some(f));
    col_origin.set_fixed_width(200);
    col_origin.set_resizable(true);
    col_origin.set_sorter(Some(&key_sorter(|e| e.origin())));

    for c in [&col_on, &col_name, &col_origin] { cv.append_column(c); }
    cv.set_model(Some(&sel));
    cv.sort_by_column(Some(&col_origin), gtk::SortType::Ascending);
    let scroll = gtk::ScrolledWindow::builder().child(&cv).vexpand(true).min_content_height(260).build();
    root.append(&scroll);

    // ---- botões ----
    let on_all = gtk::Button::with_label(&i18n::tr("enable_all"));
    let off_all = gtk::Button::with_label(&i18n::tr("disable_all"));
    let show = gtk::Button::with_label(&i18n::tr("show_in_folder"));
    show.set_sensitive(false);
    show.set_tooltip_text(Some(&i18n::tr("show_in_folder_hint")));
    let delete = gtk::Button::with_label(&i18n::tr("delete"));
    delete.set_sensitive(false);
    let row = gtk::Box::builder().spacing(8).build();
    let spacer = gtk::Box::builder().hexpand(true).build();
    for w in [on_all.upcast_ref::<gtk::Widget>(), off_all.upcast_ref(), show.upcast_ref(), delete.upcast_ref(), spacer.upcast_ref(), apply.upcast_ref()] { row.append(w); }
    root.append(&row);
    let status = gtk::Label::builder().xalign(0.0).wrap(true).build();
    status.add_css_class("dim-label");
    root.append(&status);

    for (btn, on) in [(&on_all, true), (&off_all, false)] {
        let (store, busy) = (store.clone(), busy.clone());
        btn.connect_clicked(move |_| {
            busy.set(true);
            for i in 0..store.n_items() { if let Some(e) = store.item(i).and_downcast::<Entry>() { e.set_enabled(on); } }
            busy.set(false);
        });
    }

    let deletable_selected = {
        let sel = sel.clone();
        move || -> Vec<Entry> {
            let bits = sel.selection();
            (0..bits.size() as u32).filter_map(|n| sel.item(bits.nth(n)).and_downcast::<Entry>()).filter(|e| e.path().is_some()).collect()
        }
    };
    // Pasta única da seleção: com vários itens, só vale se todos estiverem na mesma pasta.
    let selected_folder = {
        let sel = sel.clone();
        move || -> Option<PathBuf> {
            let bits = sel.selection();
            let mut folder: Option<PathBuf> = None;
            for n in 0..bits.size() as u32 {
                let e = sel.item(bits.nth(n)).and_downcast::<Entry>()?;
                let f = e.folder();
                match &folder {
                    None => folder = Some(f),
                    Some(prev) if *prev == f => {}
                    Some(_) => return None,
                }
            }
            folder
        }
    };
    let update_buttons: Rc<dyn Fn()> = {
        let (delete, show, ds, sf) = (delete.clone(), show.clone(), deletable_selected.clone(), selected_folder.clone());
        Rc::new(move || {
            delete.set_sensitive(!ds().is_empty());
            show.set_sensitive(sf().is_some());
        })
    };
    {
        let update_buttons = update_buttons.clone();
        sel.connect_selection_changed(move |_, _, _| update_buttons());
    }
    {
        let (status, sf) = (status.clone(), selected_folder.clone());
        show.connect_clicked(move |_| {
            let Some(dir) = sf() else { return };
            // A pasta das ações do Gaveta pode ainda não existir; cria para o usuário poder usá-la.
            let result = if dir == actions::user_dir() {
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())
            } else {
                Ok(())
            }.and_then(|_| {
                gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&dir).uri(), gio::AppLaunchContext::NONE)
                    .map_err(|e| e.to_string())
            });
            if let Err(error) = result {
                status.set_text(&i18n::trf("show_in_folder_failed", &[("error", &error)]));
            }
        });
    }
    {
        let (win, store, status, on_change, ds, update_buttons) = (win.clone(), store.clone(), status.clone(), on_change.clone(), deletable_selected.clone(), update_buttons.clone());
        delete.connect_clicked(move |_| {
            let items = ds();
            if items.is_empty() { return; }
            let msg = if items.len() == 1 {
                i18n::trf("delete_action_one", &[("name", &items[0].name())])
            } else {
                i18n::trn("delete_action", items.len() as u64)
            };
            let detail = i18n::tr("delete_action_detail");
            let d = gtk::AlertDialog::builder().message(msg.as_str()).detail(&detail).build();
            let (cancel, del) = (i18n::tr("cancel"), i18n::tr("delete"));
            d.set_buttons(&[&cancel, &del]);
            d.set_cancel_button(0);
            d.set_default_button(0);
            let (store, status, on_change, update_buttons) = (store.clone(), status.clone(), on_change.clone(), update_buttons.clone());
            d.choose(Some(&win), gio::Cancellable::NONE, move |r| {
                if !matches!(r, Ok(1)) { return; }
                let mut errors = vec![];
                for e in &items {
                    let Some(p) = e.path() else { continue };
                    match std::fs::remove_file(&p) {
                        Ok(()) => {
                            if let Some(dir) = p.parent() {
                                if dir.file_name().map_or(false, |n| n != "actions") && std::fs::remove_dir(dir).is_ok() {}
                            }
                            if let Some(pos) = store.find(e) { store.remove(pos); }
                        }
                        Err(err) => errors.push(format!("{}: {err}", p.display())),
                    }
                }
                status.set_text(&if errors.is_empty() { i18n::tr("actions_deleted") } else { i18n::trf("delete_failed", &[("errors", &errors.join("; "))]) });
                update_buttons();
                on_change();
            });
        });
    }

    // "Aplicar": grava apenas nas preferências do Gaveta (não altera o GSettings do Nemo).
    {
        let (cfg, store, on_change, status) = (cfg.clone(), store.clone(), on_change.clone(), status.clone());
        apply.connect_clicked(move |b| {
            let mut own_off: Vec<String> = vec![];
            let mut nemo_off: Vec<String> = vec![];
            for i in 0..store.n_items() {
                let Some(e) = store.item(i).and_downcast::<Entry>() else { continue };
                if !e.enabled() {
                    if e.path().is_some() { nemo_off.push(e.id()); }
                    else { own_off.push(e.id()); }
                }
            }
            {
                let mut c = cfg.borrow_mut();
                c.disabled_menu = own_off;
                c.gaveta_disabled_nemo = nemo_off;
                c.save();
                menu::apply_cfg(&c);
            }
            on_change();
            b.set_sensitive(false);
            status.set_text(&i18n::tr("changes_applied"));
        });
    }

    {
        let (cfg, fill, on_change, update_buttons) = (cfg.clone(), fill.clone(), on_change.clone(), update_buttons.clone());
        compat.connect_toggled(move |b| {
            {
                let mut c = cfg.borrow_mut();
                c.nemo_compat = b.is_active();
                c.save();
                menu::apply_cfg(&c);
            }
            fill(&cfg.borrow());
            update_buttons();
            on_change();
        });
    }
    root
}
