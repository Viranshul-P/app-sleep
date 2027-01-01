# The code

You need Windows 11 and [Rust](https://rustup.rs).

```
cargo test
cargo run
cargo run -- --status
```

| File | What it does |
| --- | --- |
| `apps/*.json` | One file for each app |
| `src/apps.rs` | Reads and checks those files |
| `src/rules.rs` | When an app may sleep. Talks to nothing, so it is easy to test |
| `src/system.rs` | Everything we ask Windows, and freezing |
| `src/engine.rs` | Every 5 seconds: look, wake what is needed, sleep one app if memory is short |
| `src/main.rs` | The icon, the menu and the options |

## How sleep works

- Most modern apps are one process with the window and many helpers. We freeze only the helpers and move their memory out
  of RAM. The process with the window stays awake, so clicks still arrive and other programs never wait for a frozen window.
- We freeze with `NtChangeProcessState`. Windows undoes it by itself when our program ends, even in a crash.
- Windows compresses the memory or writes it to disk. So "530 MB moved out" does not mean 530 MB more free memory.

## Options for testing

| Option | What it does |
| --- | --- |
| `--status` | Samples activity for about 20 seconds, prints the current status of each open app, then stops. Changes nothing |
| `--always` | Acts as if memory is always short |
| `--unused 5` | Apps may sleep after 5 seconds without use, not 10 minutes |
| `--test Code.exe` | Same as **Test an app for 1 minute** in the menu, and prints the message |
| `--only 1234` | Touches only the app with this process number |

## Checks with real apps

`checks/` holds Python scripts that start throwaway copies of apps in a place that is never shown on screen. They do not
touch the apps you have open, but they need about 2 GB of free memory.

```
pip install -r checks/requirements.txt
cargo build
python checks/app.py vscode 30
```

Results so far are in [results.md](results.md).
