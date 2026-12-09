use eframe::egui;
use std::sync::mpsc;

/// The result of work running on a background thread.
pub struct Job<T>(mpsc::Receiver<anyhow::Result<T>>);

/// Runs `work` on a new thread and repaints once it is done.
pub fn spawn<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Job<T> {
    let (sender, receiver) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = sender.send(work());
        ctx.request_repaint();
    });
    Job(receiver)
}

impl<T> Job<T> {
    pub fn poll(&self) -> Option<anyhow::Result<T>> {
        match self.0.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("the background work panicked")))
            }
        }
    }

    #[cfg(test)]
    pub fn wait(self) -> anyhow::Result<T> {
        self.0.recv()?
    }
}
