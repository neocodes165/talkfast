# TalkFast – User Guide

TalkFast is a Linux client for the chat of Nextcloud Talk only. It has no calls and no video.

Deutsche Fassung: [user-guide.de.md](user-guide.de.md)

## Install and start

- Requirements and installation: `README.txt` in the test package (Ubuntu 24.04 and newer).
- Start TalkFast from the application menu, or with `talkfast` in a terminal.
- The language follows the system (English or German). To force English: `LANGUAGE=en talkfast`.

## Sign in

1. Enter the server address, e.g. `cloud.example.org`. An address copied from the browser works too.
2. Choose **Sign in with browser**. The browser opens the Nextcloud sign-in page. With a company account (SSO) it forwards to the identity provider.
3. Grant access in the browser. TalkFast picks up the login on its own.

If that fails: choose **Sign in with an app password instead** and enter an app password. You create it in Nextcloud under *Settings → Security*.

The login is stored in the system keyring (GNOME Keyring or KWallet). Without a keyring TalkFast shows "No keyring available" and stores nothing.

## Layout

- **Left:** the conversations, newest first.
  - Bold with a number: unread messages.
  - `@`: you were mentioned.
  - Crossed-out bell: notifications off.
  - In direct messages the other person's status comes before the preview, e.g. "Away".
- **Right:** the open conversation with the composer.
- **Chat header:** kind of conversation; in direct messages also the status and status message.
- **Narrow window** (below about 600 pixels): a single column. The back arrow leads to the list.
- **Main menu** (☰ top left): New Chat, Go to Conversation, Search Messages, Status, Preferences, Keyboard Shortcuts, Log out, Quit.

## Messages

| Action | How |
|---|---|
| Send | Enter. New line: Shift+Enter |
| Reply | Arrow icon on the message, Enter on a focused message, or Ctrl+R |
| Mention | Type `@` and the start of a name, pick a suggestion with Tab or Enter |
| React | ⋮ on the message → *Add reaction…*. Clicking an existing reaction adds or removes your own |
| Edit | ⋮ → *Edit*, or Up in an empty composer for your last message. Enter saves, Escape cancels |
| Delete | ⋮ → *Delete…*. The message disappears for everyone |
| Copy text | ⋮ → *Copy text*. Copies the message as it was written |
| Open a link | Click the link, or ⋮ → *Open …* |

The server sets the limits: editing works for 24 hours. Deleting works for 6 hours unless the server allows unlimited deletion.

**Formatting:** `**bold**`, `*italic*`, `~~strikethrough~~`, `` `code` ``, code blocks with ` ``` `, headings with `#` at the start of a line, and links as `[text](https://…)`. Addresses become links on their own.

**Links with a different text:** If the link text looks like a different address than the real target, TalkFast asks before opening and shows the target. Hovering with the mouse shows the target as a tooltip.

**Files:** Shared images show as a preview, other files with their name. *Open in Nextcloud* opens the file in the browser. TalkFast cannot send files.

## Conversations

- **New Chat** (Ctrl+N): *Direct message* opens the chat as soon as you click the person. For a *Group conversation* enter a name, add members, then *Create*.
- **Go to Conversation** (Ctrl+K): type a name; Enter opens the first match.
- **Search Messages** (Ctrl+F): searches all conversations on the server, from two characters on. A hit opens the conversation and jumps to the message.
- **Conversation menu** (⋮ top right):
  - *Mark as unread*.
  - *Notifications*: *All messages*, *Mentions only* or *Off*.

  In groups without your own choice, an admin setting decides. No entry is marked then.

## Status

Main menu → *Status*: *Online*, *Away*, *Do not disturb* or *Invisible*. The check mark moves only once the server confirms the change. A change made in the browser shows in TalkFast after the next sign-in.

## Notifications, tray and autostart

- **Desktop notifications:** for what the server reports, e.g. mentions and direct messages. Clicking one opens the conversation. The open, visible conversation gets no notification.
- **How current things are:**
  - The open chat updates at once.
  - The list updates every 10 seconds.
  - Notifications arrive within seconds when the server has notify_push, otherwise within 30 seconds.
- **Tray:** Closing (X or Ctrl+W) hides the window; TalkFast keeps running in the tray. Clicking the icon brings the window back. Quit with Ctrl+Q or *Quit* in the tray menu. Without a tray (e.g. GNOME without the AppIndicator extension) closing quits the app.
- **Autostart:** *Preferences* (Ctrl+,) → *Start at login*. TalkFast then starts in the background.

## Without a connection

- A banner at the top says that there is no connection.
- Saved conversations stay readable.
- New messages wait as "Sending…" and go out once the connection is back.
- If sending fails for good, the message shows "Not sent" with *Retry* and *Discard*.

## Keyboard shortcuts

Ctrl+? shows all shortcuts in the app too.

| Shortcut | Action |
|---|---|
| Ctrl+K | Go to conversation |
| Ctrl+F | Search messages |
| Ctrl+N | New chat |
| Ctrl+, | Preferences |
| Ctrl+? | Keyboard shortcuts |
| Ctrl+W | Close window (to the tray) |
| Ctrl+Q | Quit |
| Alt+↑ / Alt+↓ | Previous / next conversation |
| Alt+Shift+↑ / ↓ | Previous / next unread conversation |
| F6 / Shift+F6 | Next / previous area: list, messages, composer |
| Escape in the composer | Cancel reply or edit, otherwise back to the list |
| Enter / Shift+Enter | Send / new line |
| ↑ in an empty composer | Edit your last message |
| Ctrl+R | Reply to the focused message |
| Tab or Enter | Pick a mention suggestion |

## Screen readers

- Each message is read as a whole: name, time, text, reactions.
- Reading character by character or word by word inside a message is not possible. As a substitute, *Copy text* copies the full text, e.g. to read it in an editor.
- New messages in the open chat are announced.

## Data and privacy

- **Message cache:** `~/.local/share/talkfast/`, encrypted. The key is in the keyring.
- **Settings:** `~/.config/talkfast/settings.ini`.
- **Log out** (main menu): revokes the app password on the server and deletes the saved messages on this computer.

## Reporting problems

- `journalctl --user -t talkfast -e` shows the log. It contains no passwords, room tokens or message texts.
- Missing icons (empty boxes) usually come from the icon theme. With Adwaita they show correctly.
