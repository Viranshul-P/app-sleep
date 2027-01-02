# App Sleep

**Puts the Windows apps you are not using to sleep when memory runs short. Open one, and it wakes up where you left it.**

Free. No account. It sends nothing anywhere.

> **Early version.** It works in our tests, but nobody has measured yet whether an 8 GB laptop feels faster with it.
> [Help us find out](https://github.com/Viranshul-P/app-sleep/issues/15).

[How it works](#how-it-works) | [Apps](#apps) | [Questions](#questions) | [Help out](#help-out)

⭐ **Like the idea? [Star the repository](https://github.com/Viranshul-P/app-sleep).** It helps other people who run short of memory find it.

## How it works

1. [Download `app-sleep.exe`](https://github.com/Viranshul-P/app-sleep/releases) and start it. A moon appears next to the clock.
2. Work as usual. When less than a fifth of your memory is free, the app you have not used for longest falls asleep. One at
   a time, and only after 10 minutes without use.
3. Open the sleeping app. It wakes up.

Click the moon to see what is asleep, wake everything, or pause.

An app always stays awake while

- you can see it on a screen,
- it plays sound or uses the microphone,
- it is downloading,
- it runs another program, such as a build in the VS Code terminal,
- or it has no window you could open to wake it.

Only apps on the list below can sleep. Windows' own programs never do.

## Apps

| Can sleep | What we saw |
| --- | --- |
| VS Code | Nothing broke. It stays awake while a program runs in its terminal |
| Google Chrome | Worked after waking. Notifications from websites, such as mail and web chat, wait until you open it |
| Microsoft Edge | The same as Chrome |
| Vivaldi | Worked after waking. A Gmail notification did not appear while it slept. Its own mail and calendar are not tested |

**These stay awake on purpose:** WhatsApp, Discord, Microsoft Teams, Slack and Telegram. Asleep, they would miss messages
and calls.

**Not tested yet:** Spotify. For any other app, [test it yourself](CONTRIBUTING.md#add-an-app). It takes 10 minutes and no
programming.

## Questions

**How much memory do I get back?**
Less than the number in the menu. That number is what moved out of memory. Windows keeps part of it in a compressed form.

**Can I lose work?**
Nothing was lost in our tests, but save your work before you rely on an early version. If App Sleep crashes or is closed,
Windows wakes every app by itself.

**What about downloads?**
An app that downloads stays awake. Very slow downloads, below about 60 KB per second, can be missed.

**Which Windows do I need?**
Windows 11.

**Why does Windows warn me when I start it?**
The file is not signed, so Windows does not know who made it. The code is all here, and you can [build it yourself](#build-it).

**How do I remove it?**
Click the moon, then **Quit**, and delete the file. It leaves nothing behind.

## Build it

You only need this to change the program. With [Rust](https://rustup.rs) installed:

```
cargo build --release
```

The program is then in `target\release\app-sleep.exe`.

## Help out

- [Test an app and add it](CONTRIBUTING.md#add-an-app), without programming
- [Pick a starter task](https://github.com/Viranshul-P/app-sleep/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)
- [Read how the code works](docs/code.md)

**Taking part in Social Winter of Code?** This project is part of SWOC Season 7. Tasks with the [`SWoC27` label](https://github.com/Viranshul-P/app-sleep/issues?q=is%3Aissue+is%3Aopen+label%3ASWoC27+no%3Aassignee) are ready to take. SWOC counts pull requests merged from 1 January, so tell us if you want yours merged sooner.

## Similar projects

- [Nyrna](https://github.com/Merrit/nyrna) freezes games and apps by hand. It does not free their memory.
- [WinDoze](https://github.com/AkashKhamkar/WinDoze) also sleeps background apps. You choose the apps yourself.
- Memory Saver in Chrome and sleeping tabs in Edge do this for single tabs. App Sleep does it for whole apps.
