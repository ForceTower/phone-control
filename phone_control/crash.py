import json
import re
from typing import Any

FRAME_LIMIT = 12


def describe_crash(contents: bytes, pid: int) -> str | None:
    _, _, body = contents.decode(errors="replace").partition("\n")
    try:
        report = json.loads(body)
    except json.JSONDecodeError:
        return None
    if report.get("pid") != pid:
        return None

    exception = report.get("exception", {})
    lines = [f"Crash: {exception.get('type', 'unknown')} {exception.get('signal', '')}".rstrip()]
    for messages in report.get("asi", {}).values():
        lines.extend(messages)
    frames = report.get("lastExceptionBacktrace") or _crashed_frames(report)
    lines.extend(_describe_frame(report, frame) for frame in frames[:FRAME_LIMIT])
    return "\n".join(lines)


def describe_logcat_crash(log: str) -> str | None:
    lines = [line.rstrip() for line in log.splitlines() if line.strip() and not line.startswith("---------")]
    for index, line in enumerate(lines):
        if match := re.match(r"Process: ([^,\s]+)", line) or re.search(r">>> (\S+) <<<", line):
            return "\n".join([f"{match[1]} crashed.", *lines[index + 1 : index + 1 + FRAME_LIMIT]])
    return None


def _crashed_frames(report: dict[str, Any]) -> list[dict[str, Any]]:
    return next((thread["frames"] for thread in report.get("threads", []) if thread.get("triggered")), [])


def _describe_frame(report: dict[str, Any], frame: dict[str, Any]) -> str:
    image = report["usedImages"][frame["imageIndex"]].get("name", "?")
    location = frame.get("symbol") or f"{frame['imageOffset']:#x}"
    source = f" ({frame['sourceFile']}:{frame.get('sourceLine')})" if "sourceFile" in frame else ""
    return f"  {image}: {location}{source}"
