import json

from phone_control.crash import describe_crash, describe_logcat_crash

REPORT = {
    "pid": 42,
    "exception": {"type": "EXC_BREAKPOINT", "signal": "SIGTRAP"},
    "asi": {"libswiftCore.dylib": ["Fatal error: out of range"]},
    "usedImages": [{"name": "MyApp"}, {}],
    "threads": [
        {"frames": [{"imageIndex": 0, "imageOffset": 1, "symbol": "idle"}]},
        {
            "triggered": True,
            "frames": [
                {"imageIndex": 0, "imageOffset": 2, "symbol": "Chart.draw()", "sourceFile": "Chart.swift", "sourceLine": 7},
                {"imageIndex": 1, "imageOffset": 255},
            ],
        },
    ],
}


def contents(report):
    return b'{"app_name":"MyApp"}\n' + json.dumps(report).encode()


def test_describes_the_crashed_thread():
    assert describe_crash(contents(REPORT), 42).splitlines() == [
        "Crash: EXC_BREAKPOINT SIGTRAP",
        "Fatal error: out of range",
        "  MyApp: Chart.draw() (Chart.swift:7)",
        "  ?: 0xff",
    ]


def test_ignores_reports_from_other_processes():
    assert describe_crash(contents(REPORT), 7) is None


def test_describes_an_android_exception():
    log = "--------- beginning of crash\nFATAL EXCEPTION: main\nProcess: com.example, PID: 9\njava.lang.IllegalStateException: no\n\tat a.b(C.kt:1)\n"

    assert describe_logcat_crash(log).splitlines() == [
        "com.example crashed.",
        "java.lang.IllegalStateException: no",
        "\tat a.b(C.kt:1)",
    ]


def test_describes_an_android_native_crash():
    log = "*** *** ***\npid: 9, tid: 9, name: main  >>> com.example <<<\nsignal 11 (SIGSEGV)\n"

    assert describe_logcat_crash(log).splitlines() == ["com.example crashed.", "signal 11 (SIGSEGV)"]


def test_no_android_crash():
    assert describe_logcat_crash("--------- beginning of crash\n") is None


def test_ignores_unreadable_reports():
    assert describe_crash(b"header\nnot json", 42) is None
