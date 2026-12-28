//! Phase 0 stand-in for `telar acp`: reads JSON-RPC requests on stdin and
//! answers `_telar/bench_stream` with paced `session/update` notifications.

use std::io::{BufRead, Write};

pub fn run() {
  let stdin = std::io::stdin();
  for line in stdin.lock().lines().map_while(Result::ok) {
    let Ok(req) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
    if req["method"] != "_telar/bench_stream" {
      continue;
    }
    let rate = req["params"]["rate"].as_u64().unwrap_or(100) as u32;
    let count = req["params"]["count"].as_u64().unwrap_or(1000) as usize;
    let mut out = std::io::stdout().lock();
    crate::paced(rate, count, |i| {
      // Flush per message when paced (latency); batch when flooding (throughput).
      writeln!(out, "{}", crate::update_json(i)).is_ok() && (rate == 0 || out.flush().is_ok())
    });
    let _ = out.flush();
  }
}
