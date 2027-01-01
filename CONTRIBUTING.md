# Help out

Thank you for helping. Most tasks need no programming, only a Windows 11 PC and a GitHub account.

| I want to | Go to |
| --- | --- |
| Test an app and add it | [Steps below](#add-an-app) |
| Change the program | [docs/code.md](docs/code.md) |

To take a task, comment "I'll take this one" on it. If you get stuck, ask there. No question is too small.

## Add an app

One app is one small file in [`apps/`](apps). It says whether the app is safe to sleep and what breaks.

You need [`app-sleep.exe`](https://github.com/Viranshul-P/app-sleep/releases). Start it, and a moon appears next to the clock.

**Save your work first.** The test freezes parts of the app for a minute.

1. Open the app and do something you can check later: type half a sentence, scroll to a place, open a menu.
2. Minimize it.
3. Click the moon next to the clock, then **Test an app for 1 minute**, then your app. A message says how much memory was
   moved out. If it says the app cannot sleep, write down why.
4. Wait half a minute, then open the app from the taskbar.
5. Check: does it open at once, is everything where you left it, does it still save, load and connect?
6. Do this three times. Then leave it asleep for the full minute once.
7. Write the file, as shown below, and open a pull request.

### A finished file

```json
{
  "name": "VS Code",
  "exe": "Code.exe",
  "sleep": "yes",
  "breaks": "Nothing found. It stays awake while a program runs in its terminal.",
  "tested": "1.148.0"
}
```

| Line | What to write |
| --- | --- |
| `name` | The app's name |
| `exe` | The name shown in the test menu |
| `sleep` | `yes` if it worked every time, `no` if anything went wrong or if people would miss messages or calls |
| `breaks` | What stops working while it sleeps, or why it must stay awake |
| `tested` | The version you tried. Needed for `yes` |
| `helpers` | Only if the app has helper programs with another name, such as `["msedgewebview2.exe"]` |

**A `no` is just as useful as a `yes`.** It protects people.

Chat, mail, calendar, music and backup apps are always `no`, because people would miss something.
