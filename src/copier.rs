// Motor de cópia/movimentação e de download (arrastar do navegador).
//
// Cópia: o caminho rápido é `copy_file_range` no kernel (reflink onde o sistema de arquivos suporta, sem
// passar os dados pelo programa), caindo para leitura/escrita em blocos grandes onde ele não existe. A
// sincronização honesta (sync_file_range em janela deslizante + fsync) só entra quando o destino é
// removível ou de rede — é lá que o progresso mentiroso machuca (pendrive arrancado, origem apagada num
// mover antes de gravar). Em disco interno ela só fazia a cópia parecer (e ser) mais lenta que a do
// Dolphin/KIO, que também só sincroniza removível/rede. Arquivos pequenos em destino removível/rede não
// levam fsync um a um: um `syncfs` no fim da operação confirma todos, e num mover a origem só é apagada
// depois dele. Mover no mesmo dispositivo é só renomear.
use gtk::{gio, glib, prelude::*};
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Write},
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, Condvar, Mutex},
    rc::Rc,
    time::{Duration, Instant, UNIX_EPOCH},
};

const CHUNK: usize = 1 << 20;          // bloco do caminho com sincronização e da leitura/escrita de reserva
const FAST_CHUNK: usize = 128 << 20;   // pedido ao copy_file_range no caminho rápido (o kernel corta no limite dele)
const SMALL_FILE: u64 = 16 << 20;      // até aqui, destino removível/rede confirma com syncfs no fim, não fsync por arquivo
const WAIT: u32 = libc::SYNC_FILE_RANGE_WAIT_BEFORE | libc::SYNC_FILE_RANGE_WRITE | libc::SYNC_FILE_RANGE_WAIT_AFTER;

#[derive(Default)]
pub struct Progress {
    pub total: AtomicU64,
    pub confirmed: AtomicU64, // bytes que já estão no dispositivo
    pub done: AtomicBool,
    pub cancel: AtomicBool,
    pub syncing: AtomicBool, // esperando o disco
    pub downloading: AtomicBool,
    pub queued: AtomicBool, // esperando a vez na fila de operações
    pub syncfs_needed: AtomicBool, // arquivo pequeno gravado em destino removível/rede, esperando o syncfs final
    pub current: Mutex<String>,
    pub error: Mutex<Option<String>>,
    pub created: Mutex<Vec<PathBuf>>,         // destinos criados ou substituídos (para selecionar no fim)
    pub downloaded: Mutex<Vec<(String, PathBuf)>>, // download: URI → arquivo criado (para o desfazer)
    pub skipped: AtomicBool,                   // algo foi pulado: ao mover, a origem não é apagada
    pub pending: Mutex<Option<Conflict>>,      // conflito esperando resposta do usuário
    pub answer: Mutex<Option<(Choice, bool, bool)>>, // resposta + "aplicar a todos" + substituir dentro ao mesclar
    pub cv: Condvar,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Choice { Skip, KeepBoth, Replace, Cancel }

pub struct Conflict {
    pub name: String,
    pub both_dirs: bool,   // pasta sobre pasta: "Mesclar"
    pub can_replace: bool, // só se os dois são pasta ou os dois são arquivo
    pub src_info: String,
    pub dst_info: String,
}

fn err(p: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| crate::i18n::trf("path_error", &[("path", &p.display().to_string()), ("error", &e.to_string())])
}

fn sync_range(fd: i32, off: u64, len: u64, flags: u32) -> i32 {
    unsafe { libc::sync_file_range(fd, off as i64, len as i64, flags) }
}

// O destino merece sincronização honesta? Só removível (pendrive, cartão, disco USB) ou rede: em disco
// interno, esperar o dispositivo a cada janela e dar fsync por arquivo só atrasa — o cache de páginas do
// kernel grava logo em seguida e ninguém arranca um SSD interno no meio da cópia. É o mesmo critério do
// KIO/Dolphin. A decisão olha a montagem do destino em /proc/self/mountinfo e, para dispositivo de bloco,
// o sysfs (removable e ancestral USB — disco USB costuma vir com removable=0).
fn needs_sync(dest: &Path) -> bool {
    let Ok(canon) = fs::canonicalize(dest) else { return false };
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let Some((fstype, _source)) = mount_of(&mountinfo, &canon) else { return false };
    if is_network_fs(&fstype) { return true; }
    if fstype.starts_with("fuse") { return true; } // GVfs (SMB/SFTP…), sshfs, rclone: trata como rede
    let Ok(meta) = fs::metadata(&canon) else { return false };
    let (maj, min) = (libc::major(meta.dev()), libc::minor(meta.dev()));
    let sys = format!("/sys/dev/block/{maj}:{min}");
    let removable = fs::read_to_string(format!("{sys}/removable")).map_or(false, |s| s.trim() == "1");
    let sys_path = fs::canonicalize(&sys).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // sem critério "/mmc": cartão SD já vem removable=1, e eMMC interno (removable=0) não pode cair aqui
    removable || sys_path.contains("/usb") || sys_path.contains("thunderbolt")
}

fn is_network_fs(fstype: &str) -> bool {
    matches!(fstype, "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "afs" | "ceph" | "glusterfs" | "davfs" | "9p" | "lustre" | "ocfs2" | "gfs2")
}

// Montagem que contém `path`: a de ponto de montagem mais longo que é prefixo dele.
// Linha do mountinfo: id pai maior:menor raiz ponto opções - tipo origem superopções.
// Espaço e outros caracteres vêm escapados em octal (\040) no ponto de montagem.
fn mount_of(mountinfo: &str, path: &Path) -> Option<(String, String)> {
    let mut best: Option<(usize, String, String)> = None;
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let lf: Vec<&str> = left.split_whitespace().collect();
        let rf: Vec<&str> = right.split_whitespace().collect();
        if lf.len() < 5 || rf.len() < 2 { continue; }
        let mount = unescape_mount(lf[4]);
        let mount_path = Path::new(&mount);
        if path == mount_path || path.starts_with(mount_path) {
            let len = mount.len();
            if best.as_ref().map_or(true, |(b, _, _)| len > *b) {
                best = Some((len, rf[0].to_string(), rf[1].to_string()));
            }
        }
    }
    best.map(|(_, fstype, source)| (fstype, source))
}

fn unescape_mount(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len()
            && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b)) {
            let v = (bytes[i + 1] - b'0') as u32 * 64 + (bytes[i + 2] - b'0') as u32 * 8 + (bytes[i + 3] - b'0') as u32;
            out.push(v as u8);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn size_of(p: &Path) -> u64 {
    let Ok(m) = fs::symlink_metadata(p) else { return 0 };
    if m.is_dir() {
        fs::read_dir(p).map(|rd| rd.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0)
    } else if m.is_file() { m.len() } else { 0 }
}

// Padrão do nome da cópia (Configurações ▸ Geral ▸ Comportamento): vazio nas configurações segue o
// padrão localizado do idioma atual (" (cópia #)", com o espaço); texto do usuário é respeitado em qualquer idioma.
pub fn copy_name_pattern() -> String {
    let custom = crate::settings::Settings::load().copy_name_pattern;
    if custom.trim().is_empty() { crate::i18n::tr("copy_name_pattern_default") } else { custom }
}

// Aplica o padrão para a cópia de número `n`: cada sequência de # vira o número com zeros à esquerda
// na largura da sequência (# -> 1, ## -> 01, ### -> 001). Sem #, o número entra depois do padrão
// (" (cópia)" -> " (cópia)", " (cópia) 2"…). O padrão é aplicado exatamente como digitado, colado
// ao nome base: o espaço separador faz parte do padrão (" -#", " item ##", "-#" sem espaço). "/" vira "-".
pub fn apply_copy_pattern(pattern: &str, n: u32) -> String {
    let pattern = pattern.replace('/', "-");
    if !pattern.contains('#') {
        return if n <= 1 { pattern } else { format!("{pattern} {n}") };
    }
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '#' {
            let mut width = 1;
            while chars.peek() == Some(&'#') { chars.next(); width += 1; }
            out.push_str(&format!("{n:0width$}"));
        } else { out.push(c); }
    }
    out
}

// Nome livre de cópia ao lado de `p`, pelo padrão configurado: "arquivo (cópia 1).txt", "arquivo Item 001.txt"…
// Teto de tentativas: padrão sem # e sem número livre não pode virar loop infinito.
pub fn copy_name(p: &Path) -> PathBuf {
    let (stem, ext) = if p.is_dir() {
        (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), String::new())
    } else {
        (p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
         p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default())
    };
    let pattern = copy_name_pattern();
    for n in 1..=100_000u32 {
        let cand = p.with_file_name(format!("{stem}{}{ext}", apply_copy_pattern(&pattern, n)));
        if fs::symlink_metadata(&cand).is_err() { return cand; }
    }
    p.with_file_name(format!("{stem} {}{ext}", std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)))
}

// Se o destino já existe, usa o nome de cópia pelo padrão (manter os dois, colar na mesma pasta, download).
fn unique(p: &Path) -> PathBuf {
    if fs::symlink_metadata(p).is_err() { return p.to_path_buf(); }
    copy_name(p)
}

// Copia um bloco pelo kernel. Devolve quantos bytes foram, ou None se copy_file_range não serve aqui
// (sistema de arquivos/kernel sem suporte, dispositivos diferentes em kernel velho…) e o chamador deve
// cair para leitura/escrita a partir da posição atual — as posições dos arquivos só avançam no sucesso.
fn kernel_copy(input: &fs::File, out: &fs::File, len: usize) -> Option<Result<usize, std::io::Error>> {
    let r = unsafe {
        libc::copy_file_range(input.as_raw_fd(), std::ptr::null_mut(), out.as_raw_fd(), std::ptr::null_mut(), len, 0)
    };
    if r >= 0 { return Some(Ok(r as usize)); }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::EOPNOTSUPP) | Some(libc::EXDEV)
        | Some(libc::EPERM) | Some(libc::EBADF) => None,
        _ => Some(Err(e)),
    }
}

// Um passo de cópia de até `len` bytes: kernel se der, senão leitura/escrita. 0 = fim do arquivo.
fn copy_step(input: &mut fs::File, out: &mut fs::File, buf: &mut [u8], len: usize, kernel: &mut bool, src: &Path, dst: &Path) -> Result<usize, String> {
    if *kernel {
        match kernel_copy(input, out, len) {
            Some(Ok(n)) => return Ok(n),
            Some(Err(e)) => return Err(err(dst)(e)),
            None => *kernel = false,
        }
    }
    let want = len.min(buf.len());
    let n = input.read(&mut buf[..want]).map_err(err(src))?;
    out.write_all(&buf[..n]).map_err(err(dst))?;
    Ok(n)
}

fn copy_loop(input: &mut fs::File, out: &mut fs::File, src: &Path, dst: &Path, meta: &fs::Metadata, p: &Progress, honest: bool) -> Result<(), String> {
    let fd = out.as_raw_fd();
    let size = meta.len();
    let mut buf = vec![0u8; CHUNK];
    let mut kernel = true;
    if !honest || size <= SMALL_FILE {
        // caminho rápido: disco interno não espera o dispositivo; arquivo pequeno em removível/rede
        // também não espera um a um (o syncfs final confirma todos de uma vez)
        loop {
            if p.cancel.load(Relaxed) { return Err(crate::i18n::tr("cancelled")); }
            let n = copy_step(input, out, &mut buf, FAST_CHUNK, &mut kernel, src, dst)?;
            if n == 0 { break; }
            p.confirmed.fetch_add(n as u64, Relaxed);
        }
        if honest { p.syncfs_needed.store(true, Relaxed); }
    } else {
        // destino removível/rede e arquivo grande: janela deslizante de sync_file_range. O progresso só
        // conta o que o dispositivo já gravou; a janela se adapta (começa em 8 MiB, dobra quando a espera
        // é curta, cai pela metade quando é longa, entre 4 e 32 MiB) para não travar em dispositivo lento
        // nem segurar o progresso à toa num rápido.
        let (mut off, mut acked) = (0u64, 0u64);
        let mut inflight: VecDeque<(u64, u64)> = VecDeque::new();
        let mut inflight_bytes = 0u64;
        let mut window = 8u64 << 20;
        let mut ranged = true; // vira false se o sistema de arquivos não suportar (FUSE etc.): fica só o fsync final
        loop {
            if p.cancel.load(Relaxed) { return Err(crate::i18n::tr("cancelled")); }
            let n = copy_step(input, out, &mut buf, CHUNK, &mut kernel, src, dst)?;
            if n == 0 { break; }
            if ranged {
                ranged = sync_range(fd, off, n as u64, libc::SYNC_FILE_RANGE_WRITE) == 0;
                inflight.push_back((off, n as u64));
                inflight_bytes += n as u64;
                while ranged && inflight_bytes > window {
                    let (o, l) = inflight.pop_front().unwrap();
                    inflight_bytes -= l;
                    p.syncing.store(true, Relaxed);
                    let t0 = Instant::now();
                    ranged = sync_range(fd, o, l, WAIT) == 0; // espera o bloco mais ANTIGO da janela
                    let waited = t0.elapsed();
                    p.syncing.store(false, Relaxed);
                    if ranged {
                        acked += l;
                        p.confirmed.fetch_add(l, Relaxed);
                        if waited < Duration::from_millis(20) { window = (window * 2).min(32 << 20); }
                        else if waited > Duration::from_millis(400) { window = (window / 2).max(4 << 20); }
                    }
                }
            }
            off += n as u64;
        }
        if let Ok(m) = meta.modified() { let _ = out.set_modified(m); }
        let _ = out.set_permissions(meta.permissions());
        p.syncing.store(true, Relaxed);
        let r = out.sync_all();
        // a entrada na pasta também precisa chegar ao dispositivo, senão o arquivo some num desligamento
        if r.is_ok() {
            if let Some(parent) = dst.parent() {
                if let Ok(dir) = fs::File::open(parent) { let _ = dir.sync_all(); }
            }
        }
        p.syncing.store(false, Relaxed);
        r.map_err(err(dst))?;
        p.confirmed.fetch_add(off - acked, Relaxed);
        return Ok(());
    }
    if let Ok(m) = meta.modified() { let _ = out.set_modified(m); }
    let _ = out.set_permissions(meta.permissions());
    Ok(())
}

fn copy_file(src: &Path, dst: &Path, meta: &fs::Metadata, p: &Progress, honest: bool) -> Result<(), String> {
    *p.current.lock().unwrap() = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut input = fs::File::open(src).map_err(err(src))?;
    let mut out = fs::OpenOptions::new().write(true).create_new(true).open(dst).map_err(err(dst))?;
    let r = copy_loop(&mut input, &mut out, src, dst, meta, p, honest);
    if r.is_err() { drop(out); let _ = fs::remove_file(dst); } // não deixa arquivo pela metade
    r
}

fn info(m: &fs::Metadata) -> String {
    let size = if m.is_dir() { crate::i18n::tr("folder_word") } else { glib::format_size_full(m.len(), glib::FormatSizeFlags::IEC_UNITS).to_string() };
    let when = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| glib::DateTime::from_unix_local(d.as_secs() as i64).ok());
    let when = crate::i18n::format_date(when);
    let when = if when == "—" { String::new() } else { when };
    format!("{size} · {when}")
}

// Espera a resposta da janela de conflito (que roda na thread principal).
fn ask(p: &Progress, c: Conflict) -> (Choice, bool, bool) {
    *p.answer.lock().unwrap() = None;
    *p.pending.lock().unwrap() = Some(c);
    let mut g = p.answer.lock().unwrap();
    loop {
        if let Some(a) = g.take() { return a; }
        if p.cancel.load(Relaxed) { return (Choice::Cancel, false, false); }
        g = p.cv.wait_timeout(g, Duration::from_millis(200)).unwrap().0;
    }
}

// Resposta guardada de "aplicar a todos": escolha + substituir dentro ao mesclar.
#[derive(Clone, Copy)]
struct State { choice: Choice, merge_replace: bool }

// Decide o destino de `src` em `dst`. None = pular. Some((destino, mesclar, política)).
// `policy` é a decisão de uma mesclagem em andamento para o que já existe dentro da pasta:
// Some(true) substitui os arquivos de dentro, Some(false) mantém os de lá e só adiciona o que
// falta. Sem política, pergunta — e a resposta da mesclagem vira a política da subárvore, para
// não perguntar arquivo por arquivo nem substituir em silêncio.
fn resolve(src: &Path, dst: &Path, p: &Progress, st: &mut Option<State>, policy: Option<bool>)
    -> Result<Option<(PathBuf, bool, Option<bool>)>, String> {
    let Ok(dm) = fs::symlink_metadata(dst) else { return Ok(Some((dst.to_path_buf(), false, policy))) };
    let sm = fs::symlink_metadata(src).map_err(err(src))?;
    let both_dirs = sm.is_dir() && dm.is_dir();
    let can_replace = both_dirs || (!sm.is_dir() && !dm.is_dir());
    if let Some(replace_inside) = policy {
        if both_dirs { return Ok(Some((dst.to_path_buf(), true, policy))); }
        if replace_inside && can_replace {
            fs::remove_file(dst).map_err(err(dst))?;
            return Ok(Some((dst.to_path_buf(), false, policy)));
        }
        return Ok(None); // manter o que já está no destino
    }
    let (choice, merge_replace) = match *st {
        Some(s) if s.choice != Choice::Replace || can_replace => (s.choice, s.merge_replace),
        _ => {
            let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (c, all, mr) = ask(p, Conflict { name, both_dirs, can_replace, src_info: info(&sm), dst_info: info(&dm) });
            if all { *st = Some(State { choice: c, merge_replace: mr }); }
            (c, mr)
        }
    };
    match choice {
        Choice::Cancel => { p.cancel.store(true, Relaxed); Err(crate::i18n::tr("cancelled")) }
        Choice::Skip => Ok(None),
        Choice::KeepBoth => Ok(Some((unique(dst), false, None))),
        Choice::Replace if both_dirs => Ok(Some((dst.to_path_buf(), true, Some(merge_replace)))),
        Choice::Replace => { fs::remove_file(dst).map_err(err(dst))?; Ok(Some((dst.to_path_buf(), false, None))) }
    }
}

fn copy_tree(src: &Path, dst: &Path, p: &Progress, st: &mut Option<State>, merge: bool, policy: Option<bool>, honest: bool) -> Result<(), String> {
    if p.cancel.load(Relaxed) { return Ok(()); }
    let meta = fs::symlink_metadata(src).map_err(err(src))?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        let t = fs::read_link(src).map_err(err(src))?;
        std::os::unix::fs::symlink(t, dst).map_err(err(dst))?;
        if honest { p.syncfs_needed.store(true, Relaxed); }
    } else if ft.is_dir() {
        if !merge { fs::create_dir(dst).map_err(err(dst))?; if honest { p.syncfs_needed.store(true, Relaxed); } }
        for e in fs::read_dir(src).map_err(err(src))? {
            let e = e.map_err(err(src))?;
            let (child, target) = (e.path(), dst.join(e.file_name()));
            match resolve(&child, &target, p, st, policy)? {
                None => { p.skipped.store(true, Relaxed); p.confirmed.fetch_add(size_of(&child), Relaxed); }
                Some((t, m, pol)) => copy_tree(&child, &t, p, st, m, pol, honest)?,
            }
        }
        let _ = fs::set_permissions(dst, meta.permissions());
    } else if ft.is_file() {
        copy_file(src, dst, &meta, p, honest)?;
    }
    Ok(())
}

fn run(srcs: &[PathBuf], dest: &Path, mv: bool, p: &Progress) -> Result<(), String> {
    p.total.store(srcs.iter().map(|s| size_of(s)).sum(), Relaxed);
    let honest = needs_sync(dest);
    let mut st: Option<State> = None;
    // num mover para removível/rede, a origem só é apagada no fim, depois do syncfs que confirma os
    // arquivos pequenos: apagar antes era justamente o risco que a sincronização honesta evita
    let mut pending_delete: Vec<PathBuf> = Vec::new();
    for s in srcs {
        if p.cancel.load(Relaxed) { break; }
        p.skipped.store(false, Relaxed);
        let name = s.file_name().ok_or_else(|| crate::i18n::trf("no_name", &[("path", &s.display().to_string())]))?;
        let wanted = dest.join(name);
        let sz = size_of(s);
        let (target, merge, policy) = if wanted == *s {
            if mv { p.confirmed.fetch_add(sz, Relaxed); continue; } // mover para onde já está
            (unique(&wanted), false, None)                          // copiar na mesma pasta: nome pelo padrão da cópia
        } else if wanted.starts_with(s) {
            return Err(crate::i18n::trf("copy_into_self", &[("path", &s.display().to_string())]));
        } else {
            match resolve(s, &wanted, p, &mut st, None)? {
                Some(t) => t,
                None => { p.skipped.store(true, Relaxed); p.confirmed.fetch_add(sz, Relaxed); continue; }
            }
        };
        if mv && !merge {
            match fs::rename(s, &target) {
                Ok(()) => { p.confirmed.fetch_add(sz, Relaxed); p.created.lock().unwrap().push(target.clone()); continue; }
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {} // outro dispositivo: copia e depois apaga
                Err(e) => return Err(crate::i18n::trf("path_error", &[("path", &s.display().to_string()), ("error", &e.to_string())])),
            }
        }
        copy_tree(s, &target, p, &mut st, merge, policy, honest)?;
        if !p.cancel.load(Relaxed) { p.created.lock().unwrap().push(target.clone()); }
        // só apaga a origem se tudo foi copiado (nada pulado) e confirmado
        if mv && !p.cancel.load(Relaxed) && !p.skipped.load(Relaxed) {
            if honest {
                pending_delete.push(s.clone());
            } else {
                let m = fs::symlink_metadata(s).map_err(err(s))?;
                (if m.is_dir() { fs::remove_dir_all(s) } else { fs::remove_file(s) }).map_err(err(s))?;
            }
        }
    }
    if honest && p.syncfs_needed.load(Relaxed) && !p.cancel.load(Relaxed) {
        p.syncing.store(true, Relaxed);
        let r = fs::File::open(dest).and_then(|dir| {
            if unsafe { libc::syncfs(dir.as_raw_fd()) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        });
        p.syncing.store(false, Relaxed);
        r.map_err(err(dest))?;
    }
    if p.cancel.load(Relaxed) { return Ok(()); } // cancelado: origens ficam (duplicar é seguro, perder não)
    for s in pending_delete {
        let m = fs::symlink_metadata(&s).map_err(err(&s))?;
        (if m.is_dir() { fs::remove_dir_all(&s) } else { fs::remove_file(&s) }).map_err(err(&s))?;
    }
    Ok(())
}

// Fila de operações de arquivo (como a do Nemo): uma operação por vez, na ordem em que foram pedidas,
// a menos que "Desativar operação de filas em arquivos" esteja ligado. Sem fila, copiar dois arquivos
// grandes ao mesmo tempo disputa o mesmo disco e os dois demoram mais.
static QUEUE: (Mutex<(u64, u64)>, Condvar) = (Mutex::new((0, 0)), Condvar::new()); // (próxima senha, senha da vez)

fn queue_turn(p: &Progress) -> Option<u64> {
    if crate::settings::Settings::load().disable_file_queue { return None; }
    let ticket = {
        let mut q = QUEUE.0.lock().unwrap();
        let t = q.0;
        q.0 += 1;
        t
    };
    p.queued.store(true, Relaxed);
    let mut q = QUEUE.0.lock().unwrap();
    while q.1 != ticket && !p.cancel.load(Relaxed) {
        q = QUEUE.1.wait_timeout(q, Duration::from_millis(200)).unwrap().0;
    }
    p.queued.store(false, Relaxed);
    Some(ticket)
}

fn queue_done(ticket: Option<u64>) {
    if let Some(t) = ticket {
        let mut q = QUEUE.0.lock().unwrap();
        if q.1 == t { q.1 += 1; }
        QUEUE.1.notify_all();
    }
}

pub fn spawn(srcs: Vec<PathBuf>, dest: PathBuf, mv: bool) -> Arc<Progress> {
    let p = Arc::new(Progress::default());
    let pc = p.clone();
    std::thread::spawn(move || {
        let ticket = queue_turn(&pc);
        if !pc.cancel.load(Relaxed) {
        if let Err(e) = run(&srcs, &dest, mv, &pc) {
            if !pc.cancel.load(Relaxed) { *pc.error.lock().unwrap() = Some(e); }
        }
        }
        queue_done(ticket);
        pc.done.store(true, Relaxed);
    });
    p
}

// Janela de progresso: atualiza a cada 100 ms a partir dos contadores atômicos.
pub fn show(parent: &gtk::Window, title: &str, p: Arc<Progress>, on_done: Rc<dyn Fn(Vec<PathBuf>)>) {
    let win = gtk::Window::builder().transient_for(parent).title(title).default_width(440).resizable(false).deletable(false).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
        .margin_start(14).margin_end(14).margin_top(14).margin_bottom(14).build();
    let cur = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Middle).build();
    let bar = gtk::ProgressBar::builder().show_text(true).build();
    let state = gtk::Label::builder().xalign(0.0).build();
    state.add_css_class("dim-label");
    let cancel = gtk::Button::with_label(&crate::i18n::tr("cancel"));
    cancel.set_halign(gtk::Align::End);
    {
        let p = p.clone();
        cancel.connect_clicked(move |b| { p.cancel.store(true, Relaxed); b.set_sensitive(false); });
    }
    for w in [cur.upcast_ref::<gtk::Widget>(), bar.upcast_ref(), state.upcast_ref(), cancel.upcast_ref()] { root.append(w); }
    win.set_child(Some(&root));
    // a janela de progresso só aparece se a operação demorar (ou se precisar perguntar algo): cópias rápidas não piscam
    let shown = Rc::new(std::cell::Cell::new(false));
    {
        let (w, p, sh) = (win.clone(), p.clone(), shown.clone());
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || { if !p.done.load(Relaxed) && !sh.get() { sh.set(true); w.present(); } });
    }
    let parent = parent.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let total = p.total.load(Relaxed).max(1);
        let confirmed = p.confirmed.load(Relaxed);
        let c = confirmed.min(total);
        if p.downloading.load(Relaxed) && confirmed >= total && !p.done.load(Relaxed) {
            // tamanho desconhecido (servidor sem Content-Length): pulsa em vez de fingir 100%
            bar.pulse();
            bar.set_text(Some(&glib::format_size_full(confirmed, glib::FormatSizeFlags::IEC_UNITS).to_string()));
        } else {
            bar.set_fraction(c as f64 / total as f64);
            bar.set_text(Some(&crate::i18n::trf("progress_of", &[
                ("done", &glib::format_size_full(c, glib::FormatSizeFlags::IEC_UNITS).to_string()),
                ("total", &glib::format_size_full(total, glib::FormatSizeFlags::IEC_UNITS).to_string()),
            ])));
        }
        cur.set_text(&p.current.lock().unwrap());
        let pending = p.pending.lock().unwrap().take();
        if let Some(c) = pending { if !shown.get() { shown.set(true); win.present(); } conflict_dialog(&win, c, p.clone()); }
        state.set_text(&if p.queued.load(Relaxed) { crate::i18n::tr("queue_waiting") }
            else if p.syncing.load(Relaxed) { crate::i18n::tr("writing_device") }
            else if p.downloading.load(Relaxed) { crate::i18n::tr("downloading") }
            else { crate::i18n::tr("copying") });
        if p.done.load(Relaxed) {
            if shown.get() { win.close(); } else { win.destroy(); }
            let created = p.created.lock().unwrap().clone();
            on_done(created);
            if let Some(e) = p.error.lock().unwrap().clone() {
                let msg = crate::i18n::tr("cannot_finish");
                gtk::AlertDialog::builder().message(msg.as_str()).detail(e.as_str()).build().show(Some(&parent));
            }
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

// Janela de conflito: o worker fica parado até a resposta.
fn conflict_dialog(parent: &gtk::Window, c: Conflict, p: Arc<Progress>) {
    let win = gtk::Window::builder().transient_for(parent).modal(true).title(crate::i18n::tr("conflict_title")).default_width(460).deletable(false).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10)
        .margin_start(16).margin_end(16).margin_top(16).margin_bottom(16).build();
    let msg = if c.both_dirs {
        crate::i18n::trf("conflict_folder", &[("name", &c.name)])
    } else {
        crate::i18n::trf("conflict_file", &[("name", &c.name)])
    };
    let title = gtk::Label::builder().label(msg.as_str()).xalign(0.0).wrap(true).build();
    title.add_css_class("heading");
    let detail = gtk::Label::builder().label(crate::i18n::trf("conflict_detail", &[("src", &c.src_info), ("dst", &c.dst_info)])).xalign(0.0).build();
    detail.add_css_class("dim-label");
    let merge_replace = gtk::CheckButton::with_label(&crate::i18n::tr("merge_replace_inside"));
    let all = gtk::CheckButton::with_label(&crate::i18n::tr("apply_to_all"));
    let row = gtk::Box::builder().spacing(8).build();
    all.set_hexpand(true);
    all.set_halign(gtk::Align::Start);
    row.append(&all);
    let mk = |label: &str, choice: Choice| {
        let b = gtk::Button::with_label(label);
        let (p, w, all, mr) = (p.clone(), win.clone(), all.clone(), merge_replace.clone());
        b.connect_clicked(move |_| {
            *p.answer.lock().unwrap() = Some((choice, all.is_active(), mr.is_active()));
            p.cv.notify_all();
            w.close();
        });
        b
    };
    row.append(&mk(&crate::i18n::tr("cancel_all"), Choice::Cancel));
    row.append(&mk(&crate::i18n::tr("skip"), Choice::Skip));
    row.append(&mk(&crate::i18n::tr("keep_both"), Choice::KeepBoth));
    if c.can_replace {
        let r = mk(&if c.both_dirs { crate::i18n::tr("merge") } else { crate::i18n::tr("replace") }, Choice::Replace);
        r.add_css_class("suggested-action");
        row.append(&r);
    }
    root.append(&title); root.append(&detail);
    if c.both_dirs { root.append(&merge_replace); }
    root.append(&row);
    win.set_child(Some(&root));
    win.present();
}

// ---------- download ao soltar do navegador ----------
// Arrastar uma imagem/link do navegador entrega uma URI http(s) (text/uri-list), não um arquivo local:
// quem solta precisa baixar. O download vai para um temporário na pasta de destino e só ganha o nome
// final no fim (nada de arquivo pela metade com nome de verdade); nome repetido vira nome pelo padrão da cópia,
// como numa cópia na mesma pasta. A leitura é pelo GIO/GVfs (backend http); se ele não estiver instalado
// ou recusar, cai para o curl, se houver. Cookies e referer do navegador não vêm junto — site que exige
// login ou bloqueia hotlink pode recusar, e aí o erro aparece na janela de progresso.

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    Some(match mime.split(';').next().unwrap_or("").trim() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/bmp" | "image/x-ms-bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/avif" => "avif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "text/html" => "html",
        "text/plain" => "txt",
        _ => return None,
    })
}

// Nome seguro para gravar: sem separadores nem controle, sem ponto/espaço nas pontas, no máximo ~200
// bytes (limite comum de nome em sistema de arquivos), preservando a extensão ao cortar.
fn sanitize_name(name: &str) -> String {
    let cleaned: String = name.chars()
        .map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim().to_string();
    if cleaned.len() <= 200 { return cleaned; }
    let (stem, ext) = match cleaned.rfind('.') {
        Some(i) if cleaned.len() - i <= 12 => (&cleaned[..i], &cleaned[i..]),
        _ => (cleaned.as_str(), ""),
    };
    let mut cut = 200usize.saturating_sub(ext.len());
    while cut > 0 && !stem.is_char_boundary(cut) { cut -= 1; }
    format!("{}{}", &stem[..cut], ext)
}

// Nome final do download: o que o servidor sugeriu (Content-Disposition/display-name), senão o último
// trecho do caminho da URI decodificado, senão "imagem"/"arquivo"; extensão do tipo de conteúdo quando
// o nome não traz uma.
fn download_name(uri: &str, suggested: Option<&str>, mime: Option<&str>) -> String {
    let from_uri = uri.split(['?', '#']).next().unwrap_or(uri)
        .rsplit('/').next().unwrap_or("")
        .to_string();
    let from_uri = glib::uri_unescape_string(&from_uri, None::<&str>)
        .map(|s| s.to_string()).unwrap_or(from_uri);
    let mut name = suggested.map(sanitize_name).filter(|n| !n.is_empty())
        .or_else(|| Some(sanitize_name(&from_uri)).filter(|n| !n.is_empty()))
        .unwrap_or_else(|| {
            if mime.map_or(false, |m| m.starts_with("image/")) { crate::i18n::tr("dropped_image") }
            else { crate::i18n::tr("dropped_file") }
        });
    let has_ext = Path::new(&name).extension().map_or(false, |e| !e.is_empty());
    if !has_ext {
        if let Some(ext) = mime.and_then(ext_for_mime) {
            name = format!("{name}.{ext}");
        }
    }
    sanitize_name(&name)
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a') as u32 + 26,
            b'0'..=b'9' => (c - b'0') as u32 + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    }
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        if chunk.len() < 2 { return None; }
        let pad = chunk.iter().filter(|b| **b == b'=').count();
        let mut acc = 0u32;
        for i in 0..4 {
            acc <<= 6;
            if i < chunk.len() && chunk[i] != b'=' { acc |= val(chunk[i])?; }
        }
        out.push((acc >> 16) as u8);
        if pad < 2 { out.push((acc >> 8) as u8); }
        if pad < 1 { out.push(acc as u8); }
    }
    Some(out)
}

// data:[tipo][;base64],dados — imagem embutida na página arrastada.
fn parse_data_uri(uri: &str) -> Option<(Vec<u8>, Option<String>)> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mut parts = meta.split(';');
    let mime = parts.next().filter(|m| !m.is_empty()).map(str::to_string);
    let is_b64 = meta.split(';').any(|p| p.eq_ignore_ascii_case("base64"));
    let bytes = if is_b64 {
        base64_decode(data)?
    } else {
        let raw = data.as_bytes();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'%' && i + 2 < raw.len() {
                let hex = std::str::from_utf8(&raw[i + 1..i + 3]).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            } else {
                out.push(raw[i]);
                i += 1;
            }
        }
        out
    };
    Some((bytes, mime))
}

// filename/filename* de um Content-Disposition, e o Content-Type, do último bloco de cabeçalhos do curl.
fn parse_headers(text: &str) -> (Option<String>, Option<String>) {
    let mut name = None;
    let mut mime = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "content-type" => mime = Some(value.to_string()),
            "content-disposition" => {
                for part in value.split(';').skip(1) {
                    let Some((k, v)) = part.trim().split_once('=') else { continue };
                    let v = v.trim().trim_matches('"');
                    match k.trim().to_ascii_lowercase().as_str() {
                        "filename*" => {
                            // RFC 5987: charset'lang'valor-percent-encoded
                            let raw = v.rsplit('\'').next().unwrap_or(v);
                            name = glib::uri_unescape_string(raw, None::<&str>).map(|s| s.to_string())
                                .or_else(|| Some(raw.to_string()));
                        }
                        "filename" if name.is_none() => name = Some(v.to_string()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    (name, mime)
}

static DOWNLOAD_SEQ: AtomicU64 = AtomicU64::new(0);

fn download_temp(dest: &Path) -> PathBuf {
    let n = DOWNLOAD_SEQ.fetch_add(1, Relaxed);
    dest.join(format!(".gaveta-download-{}-{n}.part", std::process::id()))
}

fn finish_download(temp: &Path, dest: &Path, name: &str, honest: bool) -> Result<PathBuf, String> {
    if honest {
        if let Ok(f) = fs::File::open(temp) { let _ = f.sync_all(); }
    }
    let target = unique(&dest.join(name));
    fs::rename(temp, &target).map_err(err(&target))?;
    if honest {
        if let Ok(dir) = fs::File::open(dest) { let _ = dir.sync_all(); }
    }
    Ok(target)
}

// Baixa uma URI para `dest`. Erro já vem com a URI no texto, para a janela de progresso mostrar.
fn download_one(uri: &str, dest: &Path, p: &Progress, honest: bool) -> Result<PathBuf, String> {
    let invalid = || crate::i18n::trf("download_invalid", &[("uri", uri)]);
    if let Some((bytes, mime)) = parse_data_uri(uri) {
        let name = download_name("", None, mime.as_deref());
        *p.current.lock().unwrap() = name.clone();
        p.total.fetch_add(bytes.len() as u64, Relaxed);
        let temp = download_temp(dest);
        let r = fs::write(&temp, &bytes).map_err(err(&temp))
            .and_then(|()| finish_download(&temp, dest, &name, honest));
        if r.is_err() { let _ = fs::remove_file(&temp); }
        if r.is_ok() { p.confirmed.fetch_add(bytes.len() as u64, Relaxed); }
        return r;
    }
    let scheme = uri.split(':').next().unwrap_or("").to_ascii_lowercase();
    if !uri.contains("://") || matches!(scheme.as_str(), "file" | "trash" | "computer" | "about" | "blob" | "javascript" | "mailto") {
        return Err(invalid());
    }
    *p.current.lock().unwrap() = download_name(uri, None, None);
    let temp = download_temp(dest);
    let mut suggested: Option<String> = None;
    let mut mime: Option<String> = None;

    // 1) GIO/GVfs
    let gio_result: Result<u64, String> = (|| {
        let file = gio::File::for_uri(uri);
        if let Ok(info) = file.query_info("standard::size,standard::content-type,standard::display-name",
                                           gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
            if info.size() > 0 { p.total.fetch_add(info.size() as u64, Relaxed); }
            mime = info.content_type().map(|s| s.to_string());
            let display = info.display_name().to_string();
            // display-name costuma ser o basename da URI; só vale como sugestão se trouxer extensão
            if Path::new(&display).extension().is_some() { suggested = Some(display); }
        }
        let stream = file.read(gio::Cancellable::NONE).map_err(|e| e.to_string())?;
        let mut out = fs::File::create(&temp).map_err(err(&temp))?;
        let mut got = 0u64;
        loop {
            if p.cancel.load(Relaxed) { return Err(crate::i18n::tr("cancelled")); }
            let bytes = stream.read_bytes(CHUNK, gio::Cancellable::NONE).map_err(|e| e.to_string())?;
            if bytes.is_empty() { break; }
            out.write_all(&bytes).map_err(err(&temp))?;
            got += bytes.len() as u64;
            p.confirmed.fetch_add(bytes.len() as u64, Relaxed);
        }
        Ok(got)
    })();
    match gio_result {
        Ok(_) => {
            let name = download_name(uri, suggested.as_deref(), mime.as_deref());
            let r = finish_download(&temp, dest, &name, honest);
            if r.is_err() { let _ = fs::remove_file(&temp); }
            return r;
        }
        Err(e) if p.cancel.load(Relaxed) => {
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        Err(gio_err) => {
            // desfaz o progresso parcial e tenta o curl (backend http do GVfs ausente é o caso comum)
            let partial = fs::metadata(&temp).map(|m| m.len()).unwrap_or(0);
            if partial > 0 {
                p.confirmed.fetch_sub(partial, Relaxed);
                }
            let _ = fs::remove_file(&temp);
            if !matches!(scheme.as_str(), "http" | "https" | "ftp" | "ftps") {
                return Err(format!("{}: {gio_err}", invalid()));
            }
            match download_curl(uri, &temp, p) {
                Ok((curl_name, curl_mime)) => {
                    let name = download_name(uri, curl_name.as_deref().or(suggested.as_deref()),
                                             curl_mime.as_deref().or(mime.as_deref()));
                    let r = finish_download(&temp, dest, &name, honest);
                    if r.is_err() { let _ = fs::remove_file(&temp); }
                    r
                }
                Err(curl_err) => {
                    let _ = fs::remove_file(&temp);
                    Err(format!("{}: {curl_err}", invalid()))
                }
            }
        }
    }
}

fn download_curl(uri: &str, temp: &Path, p: &Progress) -> Result<(Option<String>, Option<String>), String> {
    let headers = temp.with_extension("headers");
    let mut child = std::process::Command::new("curl")
        .args(["-L", "--fail", "--silent", "--show-error",
               "--proto", "=http,https,ftp,ftps", "--proto-redir", "=http,https,ftp,ftps",
               "-A", "Mozilla/5.0 (X11; Linux x86_64) Gaveta/1.0",
               "-o"])
        .arg(temp)
        .arg("-D").arg(&headers)
        .arg("--").arg(uri)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut counted = 0u64;
    let status = loop {
        if p.cancel.load(Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&headers);
            return Err(crate::i18n::tr("cancelled"));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let size = fs::metadata(temp).map(|m| m.len()).unwrap_or(0);
                if size > counted {
                    p.confirmed.fetch_add(size - counted, Relaxed);
                    counted = size;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                let _ = fs::remove_file(&headers);
                return Err(e.to_string());
            }
        }
    };
    let size = fs::metadata(temp).map(|m| m.len()).unwrap_or(0);
    if size > counted {
        p.confirmed.fetch_add(size - counted, Relaxed);
    }
    let header_text = fs::read_to_string(&headers).unwrap_or_default();
    let _ = fs::remove_file(&headers);
    if !status.success() {
        let mut msg = String::new();
        if let Some(mut stderr) = child.stderr.take() { let _ = stderr.read_to_string(&mut msg); }
        let msg = msg.trim().to_string();
        return Err(if msg.is_empty() { status.to_string() } else { msg });
    }
    Ok(parse_headers(&header_text))
}

fn run_download(uris: &[String], dest: &Path, p: &Progress) -> Result<(), String> {
    p.downloading.store(true, Relaxed);
    let honest = needs_sync(dest);
    let mut errors = Vec::new();
    for uri in uris {
        if p.cancel.load(Relaxed) { break; }
        match download_one(uri, dest, p, honest) {
            Ok(path) => {
                p.created.lock().unwrap().push(path.clone());
                p.downloaded.lock().unwrap().push((uri.clone(), path));
            }
            Err(e) => {
                if p.cancel.load(Relaxed) { break; }
                errors.push(e);
            }
        }
    }
    p.downloading.store(false, Relaxed);
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

pub fn spawn_download(uris: Vec<String>, dest: PathBuf) -> Arc<Progress> {
    let p = Arc::new(Progress::default());
    let pc = p.clone();
    std::thread::spawn(move || {
        let ticket = queue_turn(&pc);
        if !pc.cancel.load(Relaxed) {
            if let Err(e) = run_download(&uris, &dest, &pc) {
                if !pc.cancel.load(Relaxed) { *pc.error.lock().unwrap() = Some(e); }
            }
        }
        queue_done(ticket);
        pc.done.store(true, Relaxed);
    });
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gaveta-copier-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mount_of_picks_longest_prefix_and_unescapes() {
        let info = "\
36 35 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
37 36 8:17 / /run/media/victor/PENDRIVE rw,nosuid shared:2 - vfat /dev/sdb1 rw
38 36 0:44 / /run/media/victor/Meu\\040Disco rw shared:3 - exfat /dev/sdc1 rw
39 36 0:50 / /mnt/rede rw shared:4 - nfs4 servidor:/export rw
";
        assert_eq!(mount_of(info, Path::new("/home/victor/foto.png")).unwrap().0, "ext4");
        assert_eq!(mount_of(info, Path::new("/run/media/victor/PENDRIVE/foto.png")).unwrap().0, "vfat");
        assert_eq!(mount_of(info, Path::new("/run/media/victor/Meu Disco/foto.png")).unwrap().0, "exfat");
        assert_eq!(mount_of(info, Path::new("/mnt/rede/foto.png")).unwrap().0, "nfs4");
        assert!(is_network_fs("nfs4") && is_network_fs("cifs") && !is_network_fs("ext4") && !is_network_fs("btrfs"));
    }

    #[test]
    fn download_name_from_uri_suggestion_and_mime() {
        assert_eq!(download_name("https://exemplo.com/img/foto%20boa.jpg?w=800", None, None), "foto boa.jpg");
        assert_eq!(download_name("https://exemplo.com/img/abc123", None, Some("image/png")), "abc123.png");
        assert_eq!(download_name("https://exemplo.com/", None, Some("image/jpeg")), format!("{}.jpg", crate::i18n::tr("dropped_image")));
        assert_eq!(download_name("https://exemplo.com/x", Some("../segredo.png"), None), "_segredo.png");
        assert_eq!(download_name("https://exemplo.com/x.jpg", Some("relatorio.pdf"), Some("application/pdf")), "relatorio.pdf");
    }

    #[test]
    fn data_uri_and_headers_parse() {
        let (bytes, mime) = parse_data_uri("data:image/png;base64,aGVsbG8=").unwrap();
        assert_eq!(bytes, b"hello");
        assert_eq!(mime.as_deref(), Some("image/png"));
        let (bytes, _) = parse_data_uri("data:text/plain,ol%C3%A1").unwrap();
        assert_eq!(bytes, "olá".as_bytes());
        let (name, mime) = parse_headers(
            "HTTP/2 200\r\ncontent-type: image/jpeg\r\ncontent-disposition: attachment; filename*=UTF-8''foto%20boa.jpg\r\n\r\n");
        assert_eq!(name.as_deref(), Some("foto boa.jpg"));
        assert_eq!(mime.as_deref(), Some("image/jpeg"));
    }

    #[test]
    fn copy_fast_and_honest_keep_content() {
        // 20 MiB: acima do limite de arquivo pequeno, para exercitar a janela de sync_file_range
        let dir = temp_dir("copy");
        let src = dir.join("origem.bin");
        let data: Vec<u8> = (0..20 * 1024 * 1024u32).map(|i| (i * 31 % 251) as u8).collect();
        fs::write(&src, &data).unwrap();
        for honest in [false, true] {
            let dst = dir.join(if honest { "honesta.bin" } else { "rapida.bin" });
            let p = Progress::default();
            let meta = fs::metadata(&src).unwrap();
            copy_file(&src, &dst, &meta, &p, honest).unwrap();
            assert_eq!(fs::read(&dst).unwrap(), data);
            assert_eq!(p.confirmed.load(Relaxed), data.len() as u64);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_pattern_numbering() {
        assert_eq!(apply_copy_pattern(" (cópia #)", 1), " (cópia 1)");
        assert_eq!(apply_copy_pattern(" (cópia #)", 12), " (cópia 12)");
        assert_eq!(apply_copy_pattern(" -#", 3), " -3");
        assert_eq!(apply_copy_pattern("-#", 1), "-1");
        assert_eq!(apply_copy_pattern(" item ##", 1), " item 01");
        assert_eq!(apply_copy_pattern("P#", 2), "P2");
        assert_eq!(apply_copy_pattern(" Item ###", 7), " Item 007");
        assert_eq!(apply_copy_pattern("Arquivo ##", 123), "Arquivo 123");
        assert_eq!(apply_copy_pattern("_#_##", 5), "_5_05");
        assert_eq!(apply_copy_pattern(" (cópia)", 1), " (cópia)");
        assert_eq!(apply_copy_pattern(" (cópia)", 2), " (cópia) 2");
        assert_eq!(apply_copy_pattern("a/b #", 1), "a-b 1");
    }

    #[test]
    fn download_data_uri_saves_file() {
        let dir = temp_dir("download");
        let p = Progress::default();
        run_download(&["data:image/png;base64,aGVsbG8=".to_string()], &dir, &p).unwrap();
        let created = p.created.lock().unwrap().clone();
        assert_eq!(created.len(), 1);
        assert_eq!(fs::read(&created[0]).unwrap(), b"hello");
        assert!(created[0].extension().map_or(false, |e| e == "png"));
        let _ = fs::remove_dir_all(&dir);
    }
}
