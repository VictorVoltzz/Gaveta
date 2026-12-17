// Categorias da lateral: diálogos de criar, renomear e remover (usados pela lateral e pelo editor de marcadores).
use crate::{bookmarks::BookmarksData, i18n::{tr, trf}, settings::Settings};
use gtk::prelude::*;
use std::rc::Rc;

fn name_dialog(parent: &gtk::Window, title: &str, initial: &str, on_ok: Rc<dyn Fn(String)>) {
    let dlg = gtk::Window::builder().transient_for(parent).modal(true).title(title).default_width(340).build();
    let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_start(14).margin_end(14).margin_top(14).margin_bottom(14).build();
    let entry = gtk::Entry::builder().text(initial).activates_default(true).build();
    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let (cancel, ok) = (gtk::Button::with_label(&tr("cancel")), gtk::Button::with_label(&tr("ok")));
    ok.add_css_class("suggested-action");
    dlg.set_default_widget(Some(&ok));
    { let d = dlg.clone(); cancel.connect_clicked(move |_| d.close()); }
    let apply = {
        let (d, e) = (dlg.clone(), entry.clone());
        Rc::new(move || {
            let t = e.text().trim().to_string();
            if t.is_empty() { return; }
            d.close();
            on_ok(t);
        })
    };
    { let a = apply.clone(); ok.connect_clicked(move |_| a()); }
    { let a = apply; entry.connect_activate(move |_| a()); }
    btns.append(&cancel);
    btns.append(&ok);
    bx.append(&entry);
    bx.append(&btns);
    dlg.set_child(Some(&bx));
    dlg.present();
    entry.grab_focus();
}

// Nova categoria: pergunta o nome, cria e devolve o id.
pub fn add(parent: &gtk::Window, after: Rc<dyn Fn(String)>) {
    name_dialog(parent, &tr("add_category"), "", Rc::new(move |name| {
        let mut bd = BookmarksData::load();
        let id = bd.add_category(&name);
        after(id);
    }));
}

pub fn rename(parent: &gtk::Window, id: &str, after: Rc<dyn Fn()>) {
    let id = id.to_string();
    let cur = BookmarksData::load().category_name(&id);
    name_dialog(parent, &tr("rename_category"), &cur, Rc::new(move |name| {
        let mut bd = BookmarksData::load();
        bd.rename_category(&id, &name);
        after();
    }));
}

// Remover categoria: pergunta (a menos que o usuário tenha escolhido "não perguntar novamente").
pub fn remove(parent: &gtk::Window, id: &str, after: Rc<dyn Fn()>) {
    let id = id.to_string();
    let apply = { let (id, after) = (id.clone(), after.clone()); Rc::new(move |with_items: bool| { let mut bd = BookmarksData::load(); bd.remove_category(&id, with_items); after(); }) };
    match Settings::load().category_remove_action.as_str() {
        "delete" => return apply(true),
        "move" => return apply(false),
        _ => {}
    }
    let name = BookmarksData::load().category_name(&id);
    let dlg = gtk::Window::builder().transient_for(parent).modal(true).title(tr("remove_category")).default_width(420).build();
    let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    bx.append(&gtk::Label::builder().label(trf("remove_category_ask", &[("name", &name)])).wrap(true).xalign(0.0).build());
    let hint = gtk::Label::builder().label(tr("remove_category_hint")).wrap(true).xalign(0.0).build();
    hint.add_css_class("dim-label");
    bx.append(&hint);
    let remember = gtk::CheckButton::with_label(&tr("dont_ask_again"));
    bx.append(&remember);
    let btns = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    let (cancel, no, yes) = (gtk::Button::with_label(&tr("cancel")), gtk::Button::with_label(&tr("no")), gtk::Button::with_label(&tr("yes")));
    yes.add_css_class("destructive-action");
    { let d = dlg.clone(); cancel.connect_clicked(move |_| d.close()); }
    for (btn, with_items) in [(&yes, true), (&no, false)] {
        let (d, r, ap) = (dlg.clone(), remember.clone(), apply.clone());
        btn.connect_clicked(move |_| {
            if r.is_active() {
                let mut c = Settings::load();
                c.category_remove_action = if with_items { "delete" } else { "move" }.into();
                c.save();
            }
            d.close();
            ap(with_items);
        });
    }
    btns.append(&cancel);
    btns.append(&no);
    btns.append(&yes);
    bx.append(&btns);
    dlg.set_child(Some(&bx));
    dlg.present();
}
