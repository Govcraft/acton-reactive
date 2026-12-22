//! Run one heap experiment per process. The allocator belongs only to this tool.
use acton_reactive::prelude::{ActonApp, ActorRuntime};
use acton_reactive::runtime::Builder;
use dhat::{HeapStats, Profiler};
use std::path::PathBuf;

mod workloads;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

struct Experiment {
    name: String,
    count: u32,
    output: PathBuf,
    shutdown: bool,
}

impl Experiment {
    fn parse(mut args: impl Iterator<Item = String>) -> Option<Self> {
        let name = args.next()?;
        let count = args.next()?.parse().ok()?;
        let output = PathBuf::from(args.next()?);
        let shutdown = match args.next().as_deref() {
            None => false,
            Some("--shutdown") => true,
            _ => return None,
        };
        (args.next().is_none() && count > 0 && workloads::CASES.contains(&name.as_str())).then_some(
            Self {
                name,
                count,
                output,
                shutdown,
            },
        )
    }

    fn begin(&self) -> Profiler {
        Profiler::builder()
            .file_name(&self.output)
            .trim_backtraces(Some(32))
            .build()
    }

    fn sample(&self, profiler: Profiler, units: u64) -> Sample {
        // Take statistics before formatting any output or dropping live handles.
        let stats = HeapStats::get();
        let until_shutdown = self.shutdown.then_some(profiler);
        Sample {
            stats,
            units,
            until_shutdown,
        }
    }
}

struct Sample {
    stats: HeapStats,
    units: u64,
    until_shutdown: Option<Profiler>,
}

impl Sample {
    fn print(self, experiment: &Experiment) {
        let after = self.until_shutdown.as_ref().map(|_| HeapStats::get());
        drop(self.until_shutdown);
        let stats = self.stats;
        let retained = after.map_or_else(
            || String::from(","),
            |end| format!("{},{}", end.curr_blocks, end.curr_bytes),
        );
        println!("case,units,total_blocks,total_bytes,peak_blocks,peak_bytes,live_blocks,live_bytes,after_blocks,after_bytes");
        println!(
            "{},{},{},{},{},{},{},{},{}",
            experiment.name,
            self.units,
            stats.total_blocks,
            stats.total_bytes,
            stats.max_blocks,
            stats.max_bytes,
            stats.curr_blocks,
            stats.curr_bytes,
            retained
        );
    }
}

async fn shutdown(mut app: ActorRuntime) {
    app.shutdown_all().await.expect("shut down all actors");
}

fn main() {
    let Some(experiment) = Experiment::parse(std::env::args().skip(1)) else {
        eprintln!("Usage: acton-heap-census CASE COUNT PROFILE.json [--shutdown]");
        eprintln!("Cases: {}", workloads::CASES.join(", "));
        std::process::exit(2);
    };
    let runtime = Builder::new_current_thread()
        .build()
        .expect("start scheduler");
    let measurement = runtime.block_on(async {
        // Establish the runtime, broker, global configuration and timer first.
        let mut app = ActonApp::launch_async().await;
        workloads::warm(&mut app).await;
        let sample = workloads::measure(&experiment, &mut app, &runtime).await;
        shutdown(app).await;
        sample
    });
    drop(runtime);
    measurement.print(&experiment);
}

#[cfg(test)]
mod tests {
    use super::Experiment;

    #[test]
    fn requests_must_have_a_known_case_nonzero_count_and_one_output_path() {
        let parse = |line: &str| Experiment::parse(line.split_whitespace().map(str::to_owned));
        assert!(parse("ask 40 asks.json").is_some_and(|run| !run.shutdown));
        assert!(parse("roots 100 live.json --shutdown").is_some_and(|run| run.shutdown));
        for invalid in [
            "",
            "send 0 empty.json",
            "unknown 20 file",
            "send 1",
            "ask 10 f --other",
            "ask 10 f --shutdown extra",
        ] {
            assert!(parse(invalid).is_none(), "{invalid}");
        }
    }
}
