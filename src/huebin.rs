// Envolve um widget (um ícone) aplicando a rotação de matiz do slider "Cor do item" da lateral.
use gtk::{glib, prelude::*, subclass::prelude::*};
use std::cell::{Cell, RefCell};

glib::wrapper! {
    pub struct HueBin(ObjectSubclass<imp::HueBin>) @extends gtk::Widget;
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct HueBin {
        pub child: RefCell<Option<gtk::Widget>>,
        pub hue: Cell<f32>,
        pub bright: Cell<f32>,
        pub mono: Cell<Option<bool>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HueBin {
        const NAME: &'static str = "GavetaHueBin";
        type Type = super::HueBin;
        type ParentType = gtk::Widget;
        fn class_init(klass: &mut Self::Class) { klass.set_css_name("huebin"); }
    }

    impl ObjectImpl for HueBin {
        fn dispose(&self) { if let Some(c) = self.child.take() { c.unparent(); } }
    }

    impl WidgetImpl for HueBin {
        fn measure(&self, o: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.child.borrow().as_ref().map_or((0, 0, -1, -1), |c| c.measure(o, for_size))
        }
        fn size_allocate(&self, w: i32, h: i32, _b: i32) {
            if let Some(c) = self.child.borrow().as_ref() { c.size_allocate(&gtk::Allocation::new(0, 0, w, h), -1); }
        }
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(c) = self.child.borrow().clone() else { return };
            let (hue, bright) = (self.hue.get(), self.bright.get() / 100.0);
            if hue == 0.0 && bright == 0.0 { self.obj().snapshot_child(&c, snapshot); return; }
            let mono = match self.mono.get() {
                Some(m) => m,
                None => {
                    let m = self.obj().native().and_then(|n| n.renderer()).map_or(false, |r| crate::icon::render_is_mono(&r, gtk::WidgetPaintable::new(Some(&c)).upcast_ref()));
                    self.mono.set(Some(m));
                    m
                }
            };
            let (mat, off) = crate::icon::tint_matrix_ex(hue, bright, 1.0, mono);
            snapshot.push_color_matrix(&mat, &off);
            self.obj().snapshot_child(&c, snapshot);
            snapshot.pop();
        }
    }
}

impl HueBin {
    pub fn new(child: &impl IsA<gtk::Widget>, hue: f32, bright: f32) -> Self {
        let o: Self = glib::Object::new();
        child.as_ref().set_parent(&o);
        o.imp().child.replace(Some(child.as_ref().clone().upcast()));
        o.imp().hue.set(hue);
        o.imp().bright.set(bright);
        o
    }

    pub fn set_tint(&self, hue: f32, bright: f32) {
        self.imp().hue.set(hue);
        self.imp().bright.set(bright);
        self.queue_draw();
    }
}
