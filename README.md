# Bisbee

A chat app for [Matrix](https://matrix.org), made with [HavasuUI](https://github.com/pinaltech/Havasu-UI) and the [Matrix Rust SDK](https://github.com/matrix-org/matrix-rust-sdk).

```sh
cargo run --release
```

It needs a recent Rust: 1.97 is too old, 1.100 works. On Linux, colored emojis need a font for them, such as Noto Color Emoji.

## What it does

- Signs in with a password or in the browser, and creates accounts on servers that allow it
- Conversations between two, groups and public rooms, with invitations, search, filters, pins and mutes
- Replies, edits, reactions, mentions, pictures, files, typing notices and read receipts
- End-to-end encryption, with emoji verification, message backup and a recovery key
- Light and dark appearance, accent colors and backgrounds

Calls, threads and polls can't be used yet.

## Keys

With ⌘ on macOS and Ctrl elsewhere:

| | |
|---|---|
| ⌘N | New conversation |
| ⌘F, ⌘K | Search |
| ⌘1 – ⌘9 | Go to a conversation |
| ⌥↑, ⌥↓ | Previous, next conversation |
| ⌘I | Details |
| ⌘, | Settings |
| ↑ | Edit your last message, if nothing is typed |

## Test it

This needs Python 3. The server is [Synapse](https://github.com/element-hq/synapse), and keeps its files in `target/matrix-server`.

```sh
e2e/server.sh          # Runs a server on localhost:8008
python3 e2e/seed.py    # Fills it with people and conversations, once
```

Then sign in to `http://localhost:8008` as `mira`, with the password `password`. `seed.py` can also act as someone else, for example with `seed.py say theo "Havasu Weekend" "Hi!"`. The tests without a server run with `cargo test`.
