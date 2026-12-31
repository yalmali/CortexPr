//! Work that takes longer than a frame. It runs in a thread of its own; what
//! follows from it runs in the window, before the next frame is drawn.

use std::sync::mpsc::{Receiver, Sender, channel};

use rust_glass::Waker;

use crate::shell::Shell;

type Then = Box<dyn FnOnce(&mut Shell) + Send>;

pub struct Work {
    send: Sender<Then>,
    done: Receiver<Then>,
    /// None in tests without a window.
    pub waker: Option<Waker>,
    running: usize,
}

impl Default for Work {
    fn default() -> Self {
        let (send, done) = channel();
        Self {
            send,
            done,
            waker: None,
            running: 0,
        }
    }
}

/// Lets a running piece of work tell the window how far it is.
#[derive(Clone)]
pub struct Teller {
    send: Sender<Then>,
    waker: Option<Waker>,
}

impl Teller {
    fn send(&self, then: Then) {
        // The window may be closed meanwhile.
        if self.send.send(then).is_ok()
            && let Some(waker) = &self.waker
        {
            waker.wake();
        }
    }

    pub fn tell(&self, news: impl FnOnce(&mut Shell) + Send + 'static) {
        self.send(Box::new(news));
    }
}

impl Work {
    pub fn teller(&self) -> Teller {
        Teller {
            send: self.send.clone(),
            waker: self.waker.clone(),
        }
    }

    pub fn run<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Shell, T) + Send + 'static,
    ) {
        let teller = self.teller();
        self.running += 1;
        std::thread::spawn(move || {
            // Work that broke off must not leave the window waiting for it.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            teller.send(Box::new(move |shell| {
                shell.work.running -= 1;
                match result {
                    Ok(value) => then(shell, value),
                    Err(_) => shell.say(crate::words::t("app.brokeOff")),
                }
            }));
        });
    }

    pub fn is_busy(&self) -> bool {
        self.running > 0
    }

    pub fn finished(&self) -> Vec<Then> {
        self.done.try_iter().collect()
    }
}
