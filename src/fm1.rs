// Serviço D-Bus org.freedesktop.FileManager1: é o que navegadores e outros programas chamam em "Mostrar na
// pasta" (ShowItems), ao abrir pastas (ShowFolders) ou propriedades (ShowItemProperties). Se outro gestor
// (o Nemo) já tem o nome, o Gaveta não o toma: o sistema continua usando quem já estava lá.
use gtk::gio;

const XML: &str = r#"<node>
<interface name="org.freedesktop.FileManager1">
  <method name="ShowFolders"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
  <method name="ShowItems"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
  <method name="ShowItemProperties"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
</interface>
</node>"#;

pub fn own_name(app: &gtk::Application) {
    let app = app.clone();
    let Ok(info) = gio::DBusNodeInfo::for_xml(XML) else { return };
    let Some(iface) = info.lookup_interface("org.freedesktop.FileManager1") else { return };
    let id = gio::bus_own_name(
        gio::BusType::Session,
        "org.freedesktop.FileManager1",
        gio::BusNameOwnerFlags::NONE,
        move |conn, _| {
            let app = app.clone();
            let _ = conn
                .register_object("/org/freedesktop/FileManager1", &iface)
                .method_call(move |_, _, _, _, method, params, invocation| {
                    let uris = params.child_value(0).get::<Vec<String>>().unwrap_or_default();
                    let files: Vec<gio::File> = uris.iter().map(|u| gio::File::for_uri(u)).collect();
                    match method {
                        "ShowFolders" => crate::open_locations(&app, &files),
                        // propriedades: abre a pasta com o item selecionado (Alt+Enter mostra as propriedades)
                        _ => crate::show_items(&app, &files),
                    }
                    invocation.return_value(None);
                })
                .build();
        },
        |_, _| {},
        |_, _| {},
    );
    std::mem::forget(id);
}
