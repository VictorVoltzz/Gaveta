// Pools de threads para miniaturas. Duas filas separadas, para que um vídeo lento (processo externo) nunca
// segure a decodificação de imagens. Ordem de chegada (FIFO): a pasta preenche de cima para baixo, e itens que
// já saíram da tela se cancelam sozinhos em microssegundos (ticket do FileIcon).
use futures_channel::oneshot;
use std::{collections::VecDeque, sync::{Arc, Condvar, Mutex, OnceLock}};

type Job = Box<dyn FnOnce() + Send>;

struct Pool {
    q: Mutex<VecDeque<Job>>,
    cv: Condvar,
}

impl Pool {
    fn start(threads: usize, name: &str) -> Arc<Pool> {
        let pool = Arc::new(Pool { q: Mutex::new(VecDeque::new()), cv: Condvar::new() });
        for i in 0..threads {
            let p = pool.clone();
            let _ = std::thread::Builder::new().name(format!("{name}-{i}")).spawn(move || loop {
                let job = {
                    let mut g = p.q.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if let Some(j) = g.pop_front() { break j; }
                        g = p.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                    }
                };
                job();
            });
        }
        pool
    }

    fn push(&self, job: Job) {
        self.q.lock().unwrap_or_else(|e| e.into_inner()).push_back(job);
        self.cv.notify_one();
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    Decode,   // imagens, cache e mosaicos de pastas: CPU
    External, // thumbnailers externos (ffmpegthumbnailer etc.): processos lentos
}

static DECODE: OnceLock<Arc<Pool>> = OnceLock::new();
static EXTERNAL: OnceLock<Arc<Pool>> = OnceLock::new();

pub fn submit<T: Send + 'static>(kind: Kind, f: impl FnOnce() -> T + Send + 'static) -> oneshot::Receiver<T> {
    let (tx, rx) = oneshot::channel();
    let pool = match kind {
        Kind::Decode => DECODE.get_or_init(|| {
            let n = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 4);
            Pool::start(n, "gv-decode")
        }),
        Kind::External => EXTERNAL.get_or_init(|| Pool::start(3, "gv-ext")),
    };
    pool.push(Box::new(move || { let _ = tx.send(f()); }));
    rx
}
