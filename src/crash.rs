use regex::Regex;
use serde_json::Value;

const FRAME_LIMIT: usize = 12;

pub fn describe_report(contents: &[u8], pid: u32) -> Option<String> {
    let text = String::from_utf8_lossy(contents);
    let (_, body) = text.split_once('\n')?;
    let report: Value = serde_json::from_str(body).ok()?;
    if report["pid"].as_u64() != Some(pid.into()) {
        return None;
    }

    let kind = report["exception"]["type"].as_str().unwrap_or("unknown");
    let signal = report["exception"]["signal"].as_str().unwrap_or_default();
    let mut lines = vec![format!("Crash: {kind} {signal}").trim_end().to_owned()];
    let messages = report["asi"].as_object().into_iter().flat_map(|info| info.values());
    lines.extend(messages.filter_map(Value::as_array).flatten().filter_map(|line| Some(line.as_str()?.to_owned())));
    let frames = report["lastExceptionBacktrace"].as_array().or_else(|| {
        let threads = report["threads"].as_array()?;
        threads.iter().find(|thread| thread["triggered"] == true)?["frames"].as_array()
    });
    lines.extend(frames.into_iter().flatten().take(FRAME_LIMIT).map(|frame| describe_frame(&report, frame)));
    Some(lines.join("\n"))
}

fn describe_frame(report: &Value, frame: &Value) -> String {
    let index = frame["imageIndex"].as_u64().unwrap_or(u64::MAX) as usize;
    let image = report["usedImages"][index]["name"].as_str().unwrap_or("?");
    let location = match frame["symbol"].as_str() {
        Some(symbol) => symbol.to_owned(),
        None => format!("{:#x}", frame["imageOffset"].as_u64().unwrap_or_default()),
    };
    let source = match frame["sourceFile"].as_str() {
        Some(file) => format!(" ({file}:{})", frame["sourceLine"]),
        None => String::new(),
    };
    format!("  {image}: {location}{source}")
}

pub fn describe_logcat(log: &str) -> Option<String> {
    let owner = Regex::new(r"^Process: ([^,\s]+)|>>> (\S+) <<<").expect("valid pattern");
    let lines: Vec<_> =
        log.lines().map(str::trim_end).filter(|line| !line.is_empty() && !line.starts_with("---------")).collect();
    lines.iter().enumerate().find_map(|(index, line)| {
        let found = owner.captures(line)?;
        let app = found.get(1).or_else(|| found.get(2))?.as_str();
        let details = lines.iter().skip(index + 1).take(FRAME_LIMIT).copied();
        Some(std::iter::once(format!("{app} crashed.").as_str()).chain(details).collect::<Vec<_>>().join("\n"))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn report() -> Vec<u8> {
        let body = json!({
            "pid": 42,
            "exception": {"type": "EXC_BREAKPOINT", "signal": "SIGTRAP"},
            "asi": {"libswiftCore.dylib": ["Fatal error: out of range"]},
            "usedImages": [{"name": "MyApp"}, {}],
            "threads": [
                {"frames": [{"imageIndex": 0, "imageOffset": 1, "symbol": "idle"}]},
                {"triggered": true, "frames": [
                    {"imageIndex": 0, "imageOffset": 2, "symbol": "Chart.draw()", "sourceFile": "Chart.swift", "sourceLine": 7},
                    {"imageIndex": 1, "imageOffset": 255},
                ]},
            ],
        });
        format!("{{\"app_name\":\"MyApp\"}}\n{body}").into_bytes()
    }

    #[test]
    fn describes_the_crashed_thread() {
        assert_eq!(
            describe_report(&report(), 42).unwrap(),
            "Crash: EXC_BREAKPOINT SIGTRAP\nFatal error: out of range\n  MyApp: Chart.draw() (Chart.swift:7)\n  ?: 0xff"
        );
    }

    #[test]
    fn ignores_other_processes_and_unreadable_reports() {
        assert_eq!(describe_report(&report(), 7), None);
        assert_eq!(describe_report(b"header\nnot json", 42), None);
    }

    #[test]
    fn describes_an_android_exception() {
        let log = "--------- beginning of crash\nFATAL EXCEPTION: main\nProcess: com.example, PID: 9\n\
                   java.lang.IllegalStateException: no\n\tat a.b(C.kt:1)\n";
        assert_eq!(
            describe_logcat(log).unwrap(),
            "com.example crashed.\njava.lang.IllegalStateException: no\n\tat a.b(C.kt:1)"
        );
    }

    #[test]
    fn describes_an_android_native_crash() {
        let log = "*** *** ***\npid: 9, tid: 9, name: main  >>> com.example <<<\nsignal 11 (SIGSEGV)\n";
        assert_eq!(describe_logcat(log).unwrap(), "com.example crashed.\nsignal 11 (SIGSEGV)");
        assert_eq!(describe_logcat("--------- beginning of crash\n"), None);
    }
}
