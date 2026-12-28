// Renomeação em lote: padrão de nome ([nome], [ext], [data], ####), localizar/substituir, caixa das letras
// e, se preferir, uma ferramenta externa (ex.: bulky %F). Mostra uma prévia e avisa de conflitos antes de renomear.
use crate::settings::Settings;
use gtk::{glib, prelude::*};
use std::{fs, path::{Path, PathBuf}, rc::Rc};

struct Opts { pattern: String, find: String, repl: String, ignore_case: bool, case: u32, keep_ext: bool, start: usize }

fn mtime(p: &Path) -> String {
    fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| glib::DateTime::from_unix_local(d.as_secs() as i64).ok())
        .and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.to_string()).unwrap_or_default()
}

fn expand(pat: &str, stem: &str, ext: &str, old: &Path, n: usize) -> String {
    let cs: Vec<char> = pat.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < cs.len() {
        if cs[i] == '#' {
            let mut j = i;
            while j < cs.len() && cs[j] == '#' { j += 1; }
            out += &format!("{:0w$}", n, w = j - i);
            i = j;
        } else if cs[i] == '[' {
            let rest: String = cs[i..].iter().collect();
            let tok = ["[nome]", "[name]", "[ext]", "[data]", "[date]"].into_iter().find(|t| rest.starts_with(t));
            if let Some(tok) = tok {
                match tok {
                    "[nome]" | "[name]" => out += stem,
                    "[ext]" => out += ext,
                    _ => out += &mtime(old),
                }
                i += tok.len();
            } else { out.push('['); i += 1; }
        } else { out.push(cs[i]); i += 1; }
    }
    out
}

fn replace(hay: &str, find: &str, repl: &str, ic: bool) -> String {
    if !ic { return hay.replace(find, repl); }
    let (h, n) = (hay.to_lowercase(), find.to_lowercase());
    if h.len() != hay.len() { return hay.replace(find, repl); }
    let (mut out, mut last) = (String::new(), 0);
    while let Some(p) = h[last..].find(&n) {
        out += &hay[last..last + p];
        out += repl;
        last += p + n.len();
    }
    out += &hay[last..];
    out
}

fn title(s: &str) -> String {
    let mut up = true;
    s.chars().map(|c| {
        let r = if up { c.to_uppercase().next().unwrap_or(c) } else { c.to_lowercase().next().unwrap_or(c) };
        up = !c.is_alphanumeric();
        r
    }).collect()
}

fn new_name(old: &Path, i: usize, o: &Opts) -> String {
    let stem = old.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = old.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let mut name = expand(&o.pattern, &stem, &ext, old, o.start + i);
    if !o.find.is_empty() { name = replace(&name, &o.find, &o.repl, o.ignore_case); }
    name = match o.case { 1 => name.to_lowercase(), 2 => name.to_uppercase(), 3 => title(&name), _ => name };
    if o.keep_ext && !ext.is_empty() { name.push('.'); name.push_str(&ext); }
    name
}

// Duas fases (nome temporário, depois o final): permite trocas como a→b e b→a. Desfaz se algo falhar.
fn apply(rows: &[(PathBuf, String)]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let todo: Vec<(&PathBuf, &String)> = rows.iter()
        .filter(|(p, n)| p.file_name().map_or(true, |o| o.to_string_lossy() != n.as_str()))
        .map(|(p, n)| (p, n)).collect();
    let tmps: Vec<PathBuf> = todo.iter().enumerate()
        .map(|(i, (p, _))| p.with_file_name(format!(".gaveta-tmp-{}-{i}", std::process::id()))).collect();
    for (i, (p, _)) in todo.iter().enumerate() {
        if let Err(e) = fs::rename(p, &tmps[i]) {
            for j in 0..i { let _ = fs::rename(&tmps[j], todo[j].0); }
            return Err(crate::i18n::trf("path_error", &[("path", &p.display().to_string()), ("error", &e.to_string())]));
        }
    }
    for (i, (p, n)) in todo.iter().enumerate() {
        let dest = p.with_file_name(n);
        if let Err(e) = fs::rename(&tmps[i], &dest) {
            for j in i..todo.len() { let _ = fs::rename(&tmps[j], todo[j].0); }
            return Err(crate::i18n::trf("path_error", &[("path", &dest.display().to_string()), ("error", &e.to_string())]));
        }
    }
    Ok(rows.iter().filter(|(p, n)| p.file_name().map_or(true, |o| o.to_string_lossy() != n.as_str()))
        .map(|(p, n)| (p.clone(), p.with_file_name(n))).collect())
}

pub fn open(parent: &gtk::Window, paths: Vec<PathBuf>, on_start: Rc<dyn Fn()>, on_done: Rc<dyn Fn(Vec<(PathBuf, PathBuf)>)>, on_cancel: Rc<dyn Fn()>) {
    let cfg = Settings::load();
    let paths = Rc::new(paths);
    let win = gtk::Window::builder().transient_for(parent).modal(true).title(crate::i18n::tr("bulk_title")).default_width(560).default_height(640).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
        .margin_start(14).margin_end(14).margin_top(14).margin_bottom(14).build();
    let field = |label: &str, w: &gtk::Widget| {
        let b = gtk::Box::builder().spacing(8).build();
        b.append(&gtk::Label::builder().label(label).xalign(0.0).width_chars(16).build());
        w.set_hexpand(true);
        b.append(w);
        b
    };

    let pattern = gtk::Entry::builder().text("[nome]")
        .tooltip_text(crate::i18n::tr("bulk_tooltip")).build();
    let find = gtk::Entry::new();
    let repl = gtk::Entry::new();
    let ic = gtk::CheckButton::with_label(&crate::i18n::tr("ignore_case"));
    let cases = [crate::i18n::tr("case_keep"), crate::i18n::tr("case_lower"), crate::i18n::tr("case_upper"), crate::i18n::tr("case_title")];
    let case_refs: Vec<&str> = cases.iter().map(|s| s.as_str()).collect();
    let case = gtk::DropDown::from_strings(&case_refs);
    let keep = gtk::CheckButton::with_label(&crate::i18n::tr("keep_ext"));
    keep.set_active(true);
    let start = gtk::SpinButton::with_range(0.0, 999999.0, 1.0);
    start.set_value(1.0);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    let scroll = gtk::ScrolledWindow::builder().child(&list).vexpand(true).min_content_height(160).build();
    let status = gtk::Label::builder().xalign(0.0).build();
    let ok = gtk::Button::with_label(&crate::i18n::tr("rename"));
    ok.add_css_class("suggested-action");
    let cancel = gtk::Button::with_label(&crate::i18n::tr("cancel"));
    let ext_entry = gtk::Entry::builder().text(cfg.bulk_command.as_str()).hexpand(true).build();
    let ext_btn = gtk::Button::with_label(&crate::i18n::tr("open_tool"));

    root.append(&gtk::Label::builder().label(crate::i18n::trn("bulk_count", paths.len() as u64)).xalign(0.0).build());
    root.append(&field(&crate::i18n::tr("field_name"), pattern.upcast_ref()));
    root.append(&field(&crate::i18n::tr("field_find"), find.upcast_ref()));
    root.append(&field(&crate::i18n::tr("field_replace"), repl.upcast_ref()));
    root.append(&ic);
    root.append(&field(&crate::i18n::tr("field_case"), case.upcast_ref()));
    root.append(&field(&crate::i18n::tr("field_start"), start.upcast_ref()));
    root.append(&keep);
    root.append(&scroll);
    root.append(&status);
    let ext_row = gtk::Box::builder().spacing(8).build();
    ext_row.append(&gtk::Label::new(Some(&crate::i18n::tr("external_tool"))));
    ext_row.append(&ext_entry);
    ext_row.append(&ext_btn);
    root.append(&ext_row);
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    buttons.append(&cancel);
    buttons.append(&ok);
    root.append(&buttons);

    // prévia e verificação de conflitos, refeitas a cada mudança
    let rows: Rc<std::cell::RefCell<Vec<(PathBuf, String)>>> = Rc::default();
    let update: Rc<dyn Fn()> = {
        let (pattern, find, repl, ic, case, keep, start) = (pattern.clone(), find.clone(), repl.clone(), ic.clone(), case.clone(), keep.clone(), start.clone());
        let (list, status, ok, rows, paths) = (list.clone(), status.clone(), ok.clone(), rows.clone(), paths.clone());
        Rc::new(move || {
            let o = Opts {
                pattern: pattern.text().to_string(), find: find.text().to_string(), repl: repl.text().to_string(),
                ignore_case: ic.is_active(), case: case.selected(), keep_ext: keep.is_active(), start: start.value() as usize,
            };
            let new: Vec<(PathBuf, String)> = paths.iter().enumerate().map(|(i, p)| (p.clone(), new_name(p, i, &o))).collect();
            let bad: Vec<bool> = new.iter().enumerate().map(|(i, (p, n))| {
                let target = p.with_file_name(n);
                let invalid = n.is_empty() || n.contains('/') || n == "." || n == "..";
                let dup = new.iter().enumerate().any(|(j, (q, m))| j != i && q.parent() == p.parent() && m == n);
                let exists = target != *p && fs::symlink_metadata(&target).is_ok() && !paths.contains(&target);
                invalid || dup || exists
            }).collect();
            while let Some(c) = list.first_child() { list.remove(&c); }
            for (i, (p, n)) in new.iter().enumerate() {
                let old = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let txt = format!("{old}  →  {n}{}", if bad[i] { "   ⚠" } else { "" });
                let l = gtk::Label::builder().label(txt.as_str()).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
                if bad[i] { l.add_css_class("error"); }
                list.append(&l);
            }
            let nbad = bad.iter().filter(|b| **b).count();
            let changed = new.iter().filter(|(p, n)| p.file_name().map_or(true, |o| o.to_string_lossy() != n.as_str())).count();
            status.set_text(&if nbad > 0 {
                crate::i18n::trn("bulk_conflicts", nbad as u64)
            } else { crate::i18n::trn("bulk_will", changed as u64) });
            ok.set_sensitive(nbad == 0 && changed > 0);
            *rows.borrow_mut() = new;
        })
    };
    for e in [&pattern, &find, &repl] { let u = update.clone(); e.connect_changed(move |_| u()); }
    for c in [&ic, &keep] { let u = update.clone(); c.connect_toggled(move |_| u()); }
    { let u = update.clone(); case.connect_selected_notify(move |_| u()); }
    { let u = update.clone(); start.connect_value_changed(move |_| u()); }

    { let w = win.clone(); cancel.connect_clicked(move |_| w.close()); }
    {
        // fechar sem renomear (Cancelar, X, ferramenta externa) avisa quem chamou, para ele
        // desfazer o que preparou (ex.: religar o monitor da pasta); sucesso avisa pelo on_done
        let done = Rc::new(std::cell::Cell::new(false));
        let (d, oc) = (done.clone(), on_cancel.clone());
        win.connect_close_request(move |_| { if !d.get() { oc(); } glib::Propagation::Proceed });
        let (w, rows) = (win.clone(), rows.clone());
        ok.connect_clicked(move |_| {
            on_start();
            let r = apply(&rows.borrow());
            match r {
                Ok(new_paths) => { done.set(true); w.close(); on_done(new_paths); }
                Err(e) => {
                    on_cancel();
                    let msg = crate::i18n::tr("cannot_rename");
                    gtk::AlertDialog::builder().message(msg.as_str()).detail(e.as_str()).build().show(Some(&w))
                },
            }
        });
    }
    {
        let (w, e, ps) = (win.clone(), ext_entry.clone(), paths.clone());
        ext_btn.connect_clicked(move |_| {
            let cmd = e.text().to_string();
            let mut c = Settings::load();
            c.bulk_command = cmd.clone();
            c.save();
            crate::actions::run_command(&cmd, &ps);
            w.close();
        });
    }
    update();
    win.set_child(Some(&root));
    win.present();
}
