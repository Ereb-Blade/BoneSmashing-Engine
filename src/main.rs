use bone_smashing_engine::app::{App, BenchmarkConfig};
use winit::event_loop::{ControlFlow, EventLoop};

#[derive(Debug)]
struct CliOptions {
    benchmark: Option<BenchmarkConfig>,
    gameplay_demo: bool,
    sample_assets: bool,
}

fn parse_cli_options(args: impl Iterator<Item = String>) -> Result<CliOptions, String> {
    let mut args: Vec<_> = args.collect();
    let gameplay_demo = args.iter().any(|argument| argument == "--gameplay-demo");
    args.retain(|argument| argument != "--gameplay-demo");
    let sample_assets = args.iter().any(|argument| argument == "--sample-assets");
    args.retain(|argument| argument != "--sample-assets");
    let benchmark = BenchmarkConfig::from_args(args.into_iter())?;

    if sample_assets && benchmark.is_some() {
        return Err("--sample-assets cannot be combined with benchmark options".to_owned());
    }
    if sample_assets && gameplay_demo {
        return Err("--sample-assets cannot be combined with --gameplay-demo".to_owned());
    }

    Ok(CliOptions {
        benchmark,
        gameplay_demo,
        sample_assets,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = match parse_cli_options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = match options.benchmark {
        Some(_) if options.gameplay_demo => {
            return Err("--gameplay-demo cannot be combined with benchmark options".into());
        }
        Some(config) => App::with_benchmark(config),
        None if options.gameplay_demo => App::new().with_gameplay_demo(),
        None if options.sample_assets => App::new().with_sample_assets(),
        None => App::new(),
    };
    event_loop.run_app(&mut app)?;
    if !app.benchmark_completed() {
        return Err("Benchmark exited before all runs completed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<CliOptions, String> {
        parse_cli_options(arguments.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn cli_accepts_sample_assets_without_enabling_benchmark() {
        let options = parse(&["--sample-assets"]).unwrap();

        assert!(options.sample_assets);
        assert!(!options.gameplay_demo);
        assert!(options.benchmark.is_none());
    }

    #[test]
    fn cli_without_mode_flags_keeps_regular_editor_startup() {
        let options = parse(&[]).unwrap();

        assert!(!options.sample_assets);
        assert!(!options.gameplay_demo);
        assert!(options.benchmark.is_none());
    }

    #[test]
    fn cli_preserves_benchmark_options() {
        let options = parse(&["--benchmark"]).unwrap();

        assert!(options.benchmark.is_some());
        assert!(!options.sample_assets);
    }

    #[test]
    fn cli_rejects_sample_assets_with_benchmark_options() {
        let error = parse(&["--sample-assets", "--benchmark"]).unwrap_err();

        assert!(error.contains("--sample-assets cannot be combined with benchmark options"));
    }

    #[test]
    fn cli_rejects_sample_assets_with_gameplay_demo() {
        let error = parse(&["--sample-assets", "--gameplay-demo"]).unwrap_err();

        assert!(error.contains("--sample-assets cannot be combined with --gameplay-demo"));
    }

    #[test]
    fn cli_still_rejects_unknown_benchmark_options() {
        let error = parse(&["--benchmark-unknown"]).unwrap_err();

        assert!(error.contains("Unknown benchmark option: --benchmark-unknown"));
    }
}
