use log::{LevelFilter, Log, Metadata, Record};

struct Print;

impl Log for Print {
    fn enabled(&self, m: &Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &Record) {
        if self.enabled(r.metadata()) {
            println!("{} {} {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    log::set_logger(&Print).unwrap();
    log::set_max_level(LevelFilter::Debug);
    log::error!("boom {}", 1);
    log::warn!(target: "elsewhere", "attention");
    log::info!("ok");
    log::debug!("silent");
}
