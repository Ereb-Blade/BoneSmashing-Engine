use bone_smashing_engine::app::App;
use winit::event_loop::{ControlFlow, EventLoop};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let gameplay_demo = args.iter().any(|argument| argument == "--gameplay-demo");
    args.retain(|argument| argument != "--gameplay-demo");
    let benchmark = bone_smashing_engine::app::BenchmarkConfig::from_args(args.into_iter());
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = match benchmark {
        Ok(Some(_)) if gameplay_demo => {
            return Err("--gameplay-demo cannot be combined with benchmark options".into());
        }
        Ok(Some(config)) => App::with_benchmark(config),
        Ok(None) if gameplay_demo => App::new().with_gameplay_demo(),
        Ok(None) => App::new(),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    event_loop.run_app(&mut app)?;
    if !app.benchmark_completed() {
        return Err("Benchmark exited before all runs completed".into());
    }
    Ok(())
}
