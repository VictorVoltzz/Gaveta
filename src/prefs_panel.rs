// Preferências ▸ Painel: o que aparece no menu (botão direito) do ícone do Gaveta no painel.
use crate::{bookmarks::BookmarksData, i18n::tr, icons, panelmenu, prefs_extra::Cfg, settings::PanelShortcut};
use gtk::{gio, prelude::*};
use std::{cell::RefCell, rc::Rc};

pub fn page(cfg: &Cfg, win: &gtk::Window) -> gtk::Box {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    let hint = gtk::Label::builder().label(tr("panel_menu_hint")).xalign(0.0).wrap(true).build();
    hint.add_css_class("dim-label");
    page.append(&hint);
    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::Single);
    page.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).min_content_height(220).build());

    let ids: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec![]));
    let rebuild_cell: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let rebuild: Rc<dyn Fn()> = {
        let (cfg, list, ids) = (cfg.clone(), list.clone(), ids.clone());
        Rc::new(move || {
            list.remove_all();
            ids.borrow_mut().clear();
            let bd = BookmarksData::load();
            let items = panelmenu::all_shortcuts(&cfg.borrow(), &bd);
            for it in items {
                let row = gtk::ListBoxRow::new();
                let hb = gtk::Box::builder().spacing(10).margin_start(10).margin_end(10).margin_top(6).margin_bottom(6).build();
                let chk = gtk::CheckButton::new();
                chk.set_active(!cfg.borrow().panel_disabled.contains(&it.id));
                let img = gtk::Image::from_gicon(&icons::themed(&[it.icon], false));
                img.set_pixel_size(20);
                let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
                col.append(&gtk::Label::builder().label(&it.name).xalign(0.0).build());
                let p = gtk::Label::builder().label(&it.path).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
                p.add_css_class("dim-label");
                col.append(&p);
                hb.append(&chk);
                hb.append(&img);
                hb.append(&col);
                row.set_child(Some(&hb));
                list.append(&row);
                ids.borrow_mut().push(it.id.clone());
                let (c, id) = (cfg.clone(), it.id.clone());
                chk.connect_toggled(move |b| {
                    {
                        let mut d = c.borrow_mut();
                        d.panel_disabled.retain(|x| *x != id);
                        if !b.is_active() { d.panel_disabled.push(id.clone()); }
                        d.save();
                    }
                    panelmenu::update(&BookmarksData::load());
                });
            }
        })
    };
    *rebuild_cell.borrow_mut() = Some(rebuild.clone());
    rebuild();

    let bar = gtk::Box::builder().spacing(8).build();
    let (add, rm) = (gtk::Button::with_label(&tr("add_shortcut")), gtk::Button::with_label(&tr("panel_remove_shortcut")));
    bar.append(&add);
    bar.append(&rm);
    page.append(&bar);
    {
        let (cfg, rb, w) = (cfg.clone(), rebuild.clone(), win.clone());
        add.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::new();
            dlg.set_title(&tr("add_shortcut"));
            let (cfg, rb) = (cfg.clone(), rb.clone());
            dlg.select_folder(Some(&w), gio::Cancellable::NONE, move |r| {
                let Some(p) = r.ok().and_then(|f| f.path()) else { return };
                let path = p.to_string_lossy().into_owned();
                {
                    let mut d = cfg.borrow_mut();
                    if !d.panel_shortcuts.iter().any(|s| s.path == path) { d.panel_shortcuts.push(PanelShortcut { name: String::new(), path }); }
                    d.save();
                }
                panelmenu::update(&BookmarksData::load());
                rb();
            });
        });
    }
    {
        let (cfg, rb, list, ids) = (cfg.clone(), rebuild.clone(), list.clone(), ids.clone());
        rm.connect_clicked(move |_| {
            let Some(row) = list.selected_row() else { return };
            let Some(id) = ids.borrow().get(row.index() as usize).cloned() else { return };
            let Some(path) = id.strip_prefix("cust:") else { return }; // só atalhos próprios podem ser removidos
            {
                let mut d = cfg.borrow_mut();
                d.panel_shortcuts.retain(|s| s.path != path);
                d.panel_disabled.retain(|x| *x != id);
                d.save();
            }
            panelmenu::update(&BookmarksData::load());
            rb();
        });
    }
    page
}
