// Menu de contexto com ícones. O GtkPopoverMenu do GTK4 NÃO mostra o ícone de um item que tem texto (o
// GtkModelButton só exibe a imagem no modo "iconic" ou sem texto), então o menu é um Popover comum com um
// botão por item: [ícone] texto [atalho]. As ações continuam sendo as mesmas (`win.*`, `item.*`, `sb.*`).
use gtk::{gio, glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
pub struct Entry {
    pub label: String,
    pub icon: Option<gio::Icon>,
    pub action: String,
    pub target: Option<glib::Variant>,
    pub sub: Option<Vec<Entry>>, // submenu (abre num popover ao lado)
    pub check: Option<bool>,     // item marcável: Some(marcado). Ocupa o lugar do ícone
    pub disabled: bool,          // item esmaecido, que não responde ao clique
}

impl Entry {
    pub fn new(label: impl Into<String>, icon: Option<gio::Icon>, action: &str) -> Self {
        Self { label: label.into(), icon, action: action.to_string(), target: None, sub: None, check: None, disabled: false }
    }

    // Item que abre um submenu ao passar o mouse ou clicar.
    pub fn submenu(label: impl Into<String>, icon: Option<gio::Icon>, items: Vec<Entry>) -> Self {
        Self { label: label.into(), icon, action: String::new(), target: None, sub: Some(items), check: None, disabled: false }
    }

    pub fn with_target(mut self, target: glib::Variant) -> Self {
        self.target = Some(target);
        self
    }

    // Item com marca de seleção (caixa ou opção de rádio) no lugar do ícone.
    pub fn checked(mut self, on: bool) -> Self {
        self.check = Some(on);
        self.icon = None;
        self
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
}

// Popover pronto para receber o conteúdo (`set_sections`) e ser aberto com `popup()`.
pub fn new_popover(parent: &impl IsA<gtk::Widget>) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_parent(parent);
    pop.set_has_arrow(false);
    pop.set_halign(gtk::Align::Start);
    pop.set_valign(gtk::Align::Start);
    pop.add_css_class("menu");
    pop
}

// Texto do atalho de uma ação sem alvo (ex.: "Ctrl+C"), se houver.
fn accel_label(action: &str) -> Option<String> {
    let app = gio::Application::default().and_downcast::<gtk::Application>()?;
    let first = app.accels_for_action(action).into_iter().next()?;
    let (key, mods) = gtk::accelerator_parse(first.as_str())?;
    Some(gtk::accelerator_get_label(key, mods).to_string())
}

type Close = Rc<dyn Fn()>;
type OpenSub = Rc<RefCell<Option<gtk::Popover>>>;

fn item_button(close: &Close, open_sub: &OpenSub, e: &Entry, reserve_icon: bool) -> gtk::Box {
    let row = item_button_inner(close, open_sub, e, reserve_icon);
    if e.disabled { row.set_sensitive(false); }
    row
}

fn item_button_inner(close: &Close, open_sub: &OpenSub, e: &Entry, reserve_icon: bool) -> gtk::Box {
    // Uma Box própria (e não um Button): o padding/altura mínima dos botões depende do tema e deixava os itens enormes.
    let row = gtk::Box::builder().spacing(10).build();
    row.add_css_class("gv-menuitem");
    if let Some(on) = e.check {
        if on {
            let img = gtk::Image::from_icon_name("object-select-symbolic");
            img.set_pixel_size(16);
            row.append(&img);
        } else {
            row.append(&gtk::Box::builder().width_request(16).build());
        }
    } else if let Some(ic) = &e.icon {
        let img = gtk::Image::from_gicon(ic);
        img.set_pixel_size(16);
        row.append(&img);
    } else if reserve_icon {
        // mantém o texto alinhado com os itens que têm ícone
        row.append(&gtk::Box::builder().width_request(16).build());
    }
    row.append(&gtk::Label::builder().label(&e.label).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(40).build());

    if let Some(items) = &e.sub {
        let arrow = gtk::Image::from_icon_name("pan-end-symbolic");
        arrow.set_pixel_size(12);
        arrow.set_margin_start(18);
        row.append(&arrow);
        let sub = gtk::Popover::new();
        sub.set_parent(&row);
        sub.set_has_arrow(false);
        sub.set_autohide(false);
        sub.set_position(gtk::PositionType::Right);
        sub.add_css_class("menu");
        {
            let sub_close: Close = { let (c, s) = (close.clone(), sub.downgrade()); Rc::new(move || { if let Some(s) = s.upgrade() { s.popdown(); } c(); }) };
            sub.set_child(Some(&build_root(&sub_close, &vec![items.clone()])));
        }
        { let s = sub.clone(); row.connect_destroy(move |_| s.unparent()); }
        let show = {
            let (s, os) = (sub.clone(), open_sub.clone());
            Rc::new(move || {
                if let Some(old) = os.borrow_mut().take() { if old != s { old.popdown(); } }
                s.popup();
                *os.borrow_mut() = Some(s.clone());
            })
        };
        let click = gtk::GestureClick::builder().button(1).build();
        { let sh = show.clone(); click.connect_released(move |_, _, _, _| sh()); }
        row.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        {
            let (sh, r) = (show, row.downgrade());
            motion.connect_enter(move |_, _, _| {
                let (sh, r) = (sh.clone(), r.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(180), move || {
                    if r.upgrade().is_some() { sh(); }
                });
            });
        }
        row.add_controller(motion);
        return row;
    }

    // um item comum fecha o submenu que estiver aberto ao passar o mouse
    {
        let motion = gtk::EventControllerMotion::new();
        let os = open_sub.clone();
        motion.connect_enter(move |_, _, _| { if let Some(old) = os.borrow_mut().take() { old.popdown(); } });
        row.add_controller(motion);
    }
    if e.target.is_none() {
        if let Some(acc) = accel_label(&e.action) {
            let l = gtk::Label::builder().label(&acc).xalign(1.0).margin_start(24).build();
            l.add_css_class("dim-label");
            row.append(&l);
        }
    }
    let activate = {
        let (close, action, target) = (close.clone(), e.action.clone(), e.target.clone());
        Rc::new(move |w: &gtk::Box| {
            close();
            let _ = w.activate_action(&action, target.as_ref());
        })
    };
    let click = gtk::GestureClick::builder().button(1).build();
    {
        let (r, act) = (row.downgrade(), activate.clone());
        click.connect_released(move |_, _, _, _| { if let Some(r) = r.upgrade() { act(&r); } });
    }
    row.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    {
        let (r, act) = (row.downgrade(), activate);
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter | gtk::gdk::Key::space) {
                if let Some(r) = r.upgrade() { act(&r); }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    row.add_controller(keys);
    row
}

fn build_root(close: &Close, sections: &Vec<Vec<Entry>>) -> gtk::Box {
    let reserve = sections.iter().flatten().any(|e| e.icon.is_some() || e.check.is_some());
    let open_sub: OpenSub = Rc::new(RefCell::new(None));
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(0).valign(gtk::Align::Start).vexpand(false)
        .margin_top(4).margin_bottom(4).margin_start(4).margin_end(4).build();
    let mut first = true;
    for sec in sections.iter().filter(|s| !s.is_empty()) {
        if !first {
            root.append(&gtk::Separator::builder().margin_top(4).margin_bottom(4).build());
        }
        first = false;
        for e in sec { root.append(&item_button(close, &open_sub, e, reserve)); }
    }
    root
}

// Troca o conteúdo do popover: seções separadas por uma linha.
pub fn set_sections(pop: &gtk::Popover, sections: Vec<Vec<Entry>>) {
    let weak = pop.downgrade();
    let close: Close = Rc::new(move || { if let Some(p) = weak.upgrade() { p.popdown(); } });
    pop.set_child(Some(&build_root(&close, &sections)));
}
