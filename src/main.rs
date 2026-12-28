//! SeedArk server entry point.

#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[tokio::main]
async fn main() {
    if let Err(err) = seedark_rs::server::run().await {
        eprintln!("fatal: {err}");
        std::process::exit(1);
    }
}
