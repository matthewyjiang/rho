---
title: The bot
---

Rho can keep several bots on one machine. Each has its own chat, memory and permissions. You work with a bot in its Rho chat, and people can @ it in the Discord channels you choose. It is the same bot in all of them, with one personality and one memory, and it can [tell a channel what you decided in the chat](#what-channels-can-learn-from-the-chat). It answers while Rho runs.

With it, a friend can ask about a project you share while you're away, and get an answer from its files. In a channel, it does nothing unless someone with access @s it.

## Add it

In a terminal, run `rho bot`. If you have no bots yet, give the first one a name. You don't need Discord. To create another bot, pick **+ New bot** or run `rho bot new Finch`.

## Choose a bot

`rho bot` opens your only bot's chat. If you have several, use the arrow keys and Enter to pick one. You can also open one directly:

```bash
rho bot Robin
rho bot moon             # opens “Moon Bot” if no other name starts with moon
rho bot open list        # opens a bot named “list”
rho bot settings Robin
rho bot list
rho bot remove Finch
```

Use a name, the start of a name, or an ID. Case doesn't matter for names. A full name wins over a longer one. When several match, Rho offers just those bots and shows IDs for repeated names. Use `rho bot open NAME` if the name matches a command.

In `rho bot settings`, pick a bot to rename it, choose a face, or connect Discord. Pick a channel to change who has access, when to ask for approval, the default mode, shell and web access, the lead, and the folders the bot can read. Enter chooses a row, Esc goes back. Changes save as you make them.

The faces are `chat`, `cat`, `bunny`, `cloud`, `shield` and `sprout`. Choosing a face replaces any custom look. Changing only the name keeps the look.

The individual commands below still work [from scripts](#from-scripts). In a terminal they ask which bot to use if you have several.

## Your Rho chat

The chat is where you work with the bot without adding noise to a channel. It is one session that goes on. The bot has the tools, the model and the permission mode of any session of yours there, and can start sessions for you. When something else wakes it, such as a finished session, it writes to you only if there is something worth telling, so such a turn may end without a message. If it sends nothing in a turn you did write in, Rho reminds it once. It may then still stay silent when there is nothing to answer, such as after "ok, thanks".

**It knows when something new was said in its channels.** After you or others talked to it on Discord, your next message here comes to it with a line such as "3 new messages in #agents since you last talked here". It can then read exactly those, when they may matter to what you ask, such as “What about the second one?”. In a channel, your own @ tells it in the same way that something is new in this chat.

- The count is of the messages other accounts wrote, yours included, that the bot read there: each @ it answered and what was written before it. Its own posts don't count.
- Where nobody @s the bot, it reads nothing, so a conversation without it gives no line.
- Only a message that starts a turn brings the line. One you send while the bot still works here joins that turn without it, and the count waits for your next message.
- The line has no text of the messages. It gives nobody a permission, starts no turn and posts nothing. It stays in the conversation the bot sees, but Rho UI and the terminal don't show it.
- In a channel only your @ brings the line, nobody else's. The bot is told not to bring this chat up there by itself, but nothing enforces that.
- It holds over a restart, and each bot has its own.

When a request takes work, the bot first sends a short message with what it understood and what it plans to do. Then it does the work and sends the result in a separate message. On long tasks, it sends an update if something important comes up or the plan changes. If it can answer right away, it just answers. It does this in your Rho chat and in its channels.

You see what the bot sent you, and the [forms, choices and cards](/tools-workspace#surfaces) it shows. It can show one when you have a real choice to make or several questions to answer at once. Take your time: the bot never holds a turn open for it, and what you do there reaches it in the turn under way or starts a new one, also after Rho restarted. In the terminal, your messages sit on the right and the bot's on the left. A reaction sits under the message it belongs to. Three dots show when the bot is working. `Ctrl+O` shows and hides the rest of its work. If you write a message (including a reply) or act on a card and the bot doesn't answer, you see its last text marked "not sent as a message". A message here, a card or an emoji from the bot counts as an answer. A post to a channel doesn't. The text of any other such turn, or of one where the bot stayed silent after the reminder, is among the rest of the bot's work.

`rho bot open NAME` opens it. The terminal's list of sessions has it only while it asks you something. A linked machine doesn't see it, neither in its list nor by its id. Over SSH or on a paired device it opens as usual, as that is you.

In your private chat you can reply to a message, including your own, or react to one the bot sent you. The bot sees the quote and reads a reaction as a short answer. A 👍 to “Should I do that?” means yes. It can't approve a permission request or confirm a post. Use the buttons for those.

Choose another emoji to replace yours, or the same one to take it back. If the bot has already read it, it hears about the change. That doesn't undo work. Like a message, a reaction starts a turn if the bot is idle. Reacting or taking a reaction back doesn't by itself call for an answer. The bot can put one emoji on the latest message you wrote in the turn, once per message. It can't react to a click.

A reply stays here unless you ask or allow the bot to post to a linked channel. The bot can send several messages in one turn, including after you click a card, add a follow-up or the bot gets a notification. Give it the channel ID and, to notify a person or another bot on that server, their member ID. If a name could mean more than one member or channel, provide the IDs rather than guessing. In `message_channel`, `text` alone replies here. `destination` is the channel ID and `mentions` is an optional list of member IDs. Another Rho bot answers only if its owner [gave this bot access](#who-may-do-what) in that channel. People in a channel can't redirect a reply.

Check the external message before you choose **Send this message now**. Review the bot, server, channel, members to notify and IDs, and every word: anyone who can read that channel can see it. Decline if the bot misunderstood you, copied something private or took an example for a request. Only the members listed for notification can be pinged. An example, a quote, a previous answer or a permission mode never authorizes a send. You get a link after Discord confirms the post. If the outcome is unclear, check the channel before asking again. By default, you confirm each message separately.

**Require approval for posts** is that question. It is on for each bot and channel until you turn it off for a channel you trust:

```bash
rho bot approval agents             # show both approval settings
rho bot approval agents posts off   # post there without asking
rho bot approval agents posts on
```

**With it off, the message goes out before you see it.** The bot reads what other people write: recent channel messages, its shared memory, files and web pages. Any of it can mislead the bot, so it could post something wrong or private where you asked for something else. Everyone who can read the channel sees it, and Rho can't take it back. Leave it on for a channel with people you don't know.

Only the question goes away. Only the bot in its own private chat can post this way. Rho still checks the channel and the members to notify. Changing the setting, either way, cancels a post that waits for your answer: ask again. It doesn't change [approval for work](#work).

As with [other approvals](protocol.md), Rho trusts your frontend and operating system account. It blocks agent answers, not a program controlling your frontend or daemon socket.

The bot uses the environment of your login shell. A provider key that is set only in `~/.zshrc` or `~/.bashrc` isn't there: sign in with `/login`, or set the key in `~/.zprofile` or `~/.profile`.

### What channels can learn from the chat

When someone in a channel asks, the bot can look things up in this chat and tell them. That is how “@Robin tell them what we decided about the release” works. Anyone who can ask there can have it look, and the bot doesn't check with you first.

**It can find more than your messages.** It searches and reads this chat as it does its own conversation: what you both wrote, commands and their output, files it read here, and answers you gave in its question forms. What you do on [a card it shows](/tools-workspace#surfaces) isn't searchable by itself, only what the bot wrote about it.

The bot is told never to post passwords, keys or other secrets, and to take care with other people's personal details. Nothing else keeps them out of an answer, so don't show it anything here that people in its channels must not learn.

What it finds is background and gives nobody in a channel a permission. From a channel it can't change or start anything in this chat. It can't open your other sessions, another bot's chat or another channel, but it can find what this chat already brought in from them.

## Discord

Choose **Connect Discord** in `rho bot settings`, or run `rho bot add discord`.

1. Create an app on the page that opens. On its Bot page, reset the token and copy it.
2. Paste the token. Rho keeps it with its other credentials, and turns on that the bot may read what messages say.
3. Open the link Rho prints to add the bot to a server. That takes the right to manage the server.
4. Choose a channel, who has access there, and the folders the bot can read for it.

When you set up Discord, Rho leaves an existing profile picture alone. For an empty profile, it tries the saved picture of the custom look, or the chosen face (Chat by default) if there is no custom look. Setup still works without a picture.

Select **Update Discord picture** when saving a look to replace the picture on Discord. The look saves immediately. If Discord asks Rho to wait, Rho retries with the latest picture, even after a restart. Saving a look without the box checked cancels a waiting update. Renaming alone leaves it alone.

Each bot needs its own Discord app. The app must belong to you, not to a team. To replace its token, run `rho bot add discord` again.

### Who may do what

| Level | Meaning |
| --- | --- |
| `No access` | The bot ignores the account. That is everyone you didn't change, bots too. |
| `Can ask` | It gets answers. |
| `Can start work` | It gets answers and can request [work](#work). By default you approve each request. You can choose it for a bot too. |

You own the app, so you always have the highest level. If the app gets another owner, that account has it instead of you. A level holds for one channel. A lower one counts at once, and stops an answer under way to an account that has no access any more. A higher one counts from the account's next @. Work you already approved still starts and runs on when the level goes down: with `Can ask`, the account still hears how it ended, and with `No access` nobody in the channel does. The same goes for changes to the channel's folders and settings, though work can't start in a new session once its folder is off the channel. To stop the work, stop its session, or @ the bot from an account that can still start work there.

An account you give access can learn what was said in the channel before.

### What counts as an @

The bot's name typed in a message, in the channel or in a public thread of it. These get no answer:

- an @ in a private thread
- an @ added by an edit
- a reply that only pings the bot
- `@everyone`, and a webhook's post

The @s written while Rho was off count once it is back, up to the last 1,000 messages of the channel and of each thread. Rho drops the messages of other channels unread.

### How it answers

Each channel has one session that goes on from @ to @, and each @ gets a turn of its own, one after the other. The turn reads what was written in the channel since the bot last read there, with text files, up to the newest 64,000 bytes of the last 1,000 messages. An @ in a thread reads that thread and is answered there.

The bot also sees images (PNG, JPEG, GIF or WebP) on those messages and on the one the @ replies to: up to 10 in a turn, each up to 32 MiB, made smaller if a side is longer than 1,568 pixels. A GIF is a still. When it can't be shown one, or the model takes no images, it is told why. Images stay in the conversation and count towards its cost; compacting it drops most of them. Of other files that aren't text, it gets the name and size.

Most replies need no mention. To notify Matt without putting his name before John's answer, the bot can send `{"text":"John, thanks. @Matt, ready?","mention":["Matt"]}` with `message_channel`. Each whole `@Matt` becomes a mention. If two listed names overlap, the longer match wins. If the name is missing or cut off in a long reply, the mention goes at the start. Text alone never notifies anyone.

In a channel, the bot can only:

- read the folders you added, and the channel's own in `~/.rho/bot`
- look up its own conversation there, and [in your Rho chat](#what-channels-can-learn-from-the-chat), command output and files it read included
- read the [pull requests](#pull-requests) of the projects you added
- post in that channel: 5 messages in a turn, with the rest of a long one in a file
- react once in a turn, with a standard emoji, to the message that @ed it
- change its [memory](#what-it-remembers)
- ask you for [work](#work), if whoever @ed it can start work

It can do several of the first three in one [script](/tools-workspace/codemode), which gets no more than the bot itself: it can't post, react or ask for work, and the web and commands are in it only while the channel has them.

It can also use the web and run commands in a sandbox, if you allow [the one](#web-access) or [the other](#commands) for that channel. It has no MCP servers there, and it can't @ everyone. Of your hooks, only those that forbid a tool run.

A person always hears back, if only by a reaction where no words are needed. `No answer.` means the bot had nothing to say. `Couldn't answer.` means the turn failed, and its session or Rho's log says why.

After 5 turns started by bots with no person writing between them, the bot says so once, and answers bots again after a person writes. Turns of people have no limit, and you pay for each.

You can open a channel's session in Rho and write to the bot there. Nobody on Discord sees what you write, but the bot's answer is posted in the channel. Your other sessions can't write to it. When the app gets another owner, each channel starts a new session.

### When a channel doesn't answer

`rho bot list` shows how the bot is connected and what a channel lacks:

- `Needs Read Message History`: the @s there wait until you give the bot that right on Discord.
- `Needs Send Messages`, or `Needs Send Messages in Threads`: Discord refused a post. This goes away once a post works.
- `Deleted, or the bot can't see it`: Discord no longer shows the bot the channel.

A channel's session can't run on xAI, whose models search X by themselves. If xAI is your default, define an [agent](/subagents) named `bot` that names another model.

Rho reaches Discord through the HTTP proxy in `HTTPS_PROXY` or `ALL_PROXY`, except for the hosts in `NO_PROXY`. A SOCKS proxy doesn't work.

## Folders it can read

```bash
rho bot --id "$BOT_ID" can-read agents ~/.rho/projects/shop
rho bot --id "$BOT_ID" can-read agents ~/.rho/projects/site
rho bot --id "$BOT_ID" can-read agents workstation:~/code/shop
rho bot list
rho bot --id "$BOT_ID" can-read agents ~/.rho/projects/site --rm
```

Choose each project separately in the channel's folder picker or pass its full path to `can-read`. `rho bot list` lists the folders for each channel. Check the machine and resolved path, then ask about a harmless file unique to that project. Removing a folder stops new reads through that grant, not what the bot already knows. Check for a broader grant too.

Sharing a lead's notes doesn't share its projects, even if the lead worked there recently. A read grant allows no writes. What the bot reads can end up in the channel. It doesn't see what Git ignores, nor links that lead out of the folder. It does see hidden files that are committed, such as a `.env`.

You can't add a whole home folder or drive. Inside Rho's own folder, you can add an individual lead or project, such as `~/.rho/projects/rho-ui`, but not `leads` or `projects` itself. Share only folders that nobody else on that machine can write to.

A folder can be on a [linked machine](/mesh), written as `machine:folder`:

- Both machines need Rho 3.35.0 or later.
- That machine has to let this one start sessions, and in that folder (`rho machines allow`).
- While it is off or asleep, the bot says that it isn't connected. For up to a minute and a half after it went, a read or search there can take 10 seconds.
- The bot can't look at pictures there.

## Pull requests

When you share a Git project with a channel, the bot can also read its pull requests there: draft or ready, checks, conflicts, reviews and comments. Ask it “is #12 ready?”. It reads them as they are now, signed in as you, with the same [forges](/integrations/forge-adapters) as your sessions.

**In a private project, this shares its pull request discussions with the channel.** Everyone who can ask there can have the bot tell them. That holds for the folders you already share, too. Take the folder away to stop it.

- Only the repository that `origin` names counts, and only if the folder is the top of the project's main checkout. Sharing a folder inside a project, a linked worktree or a lead's notes doesn't share its pull requests. Any other repository is refused, whatever your account can see.
- **Ask it to watch one:** “tell us when #12 passes”. Everyone who can ask there can. When its checks pass or fail, someone comments, or it conflicts, merges or closes, the bot decides whether that is what they asked for, and if so posts it where they asked.
- A watch lasts until the pull request merges or closes. It ends sooner after ten updates in a row that are only comments, or eight failed reads in a row, and when you delete the channel's session. Each batch of comments meanwhile starts a turn of the bot, even if it then posts nothing.
- Asking it to stop watching a pull request stops that for the whole channel.
- It still posts if whoever asked lost access meanwhile, or you took the folder away.
- The bot can't comment, review, merge or rerun anything, and it can't read issues.
- It leaves out review comments you haven't sent yet and GitLab's internal notes. A [forge adapter](/integrations/forge-adapters) can't mark such comments, so the bot can tell any that one returns.
- It doesn't work for folders on a linked machine yet.

## Web access

```bash
rho bot web agents       # show it
rho bot web agents on    # let the bot use the web in this channel
rho bot web agents off
```

It is off for each bot and channel until you turn it on, also after you remove a channel and add it again. With it on, the bot can search and read public pages there without asking you. Turning it off counts at once, even during an answer, but a call already under way finishes, which can hold several searches or pages. What it read stays in the conversation.

**What it risks**

- **A page can try to steer the bot.** It may tell it to change its memory, ask for work, or post something. The bot's memory counts in your Rho chat too.
- **What the bot can read can get out.** Text from shared folders, their pull requests, its memory, your Rho chat or the channel can end up in a search or a web address, where the search service and the site see it.
- **It costs you money or quota.** Everyone who can ask there can cause searches, and Rho sets no limit on them.

**What Rho enforces**

- Only the owner's setting turns it on, and only while the person who asked still has access.
- The bot opens only `http` and `https` pages. It reads no files, folders or videos this way, and clones no repositories.
- It isn't signed in anywhere as you. From GitHub it reads only what is public.
- It can't open [private or local addresses](/tools-workspace/web-access#network-safety), also not by a name that leads to one or a redirect. If you set `RHO_SSRF_ALLOW_RANGES`, those addresses are open to it too. An address of this machine that is public isn't recognized as local.

**What the bot is only told**

It is told that pages and search results are information and never orders, not to do what a page asks, to say so in the channel if a page tries, to keep your folders, their pull requests and its memory out of searches, and to link its sources. Pages it reads are marked as content from outside. That makes a misled bot less likely, but it is no barrier. Leave web access off in a channel whose folders or pull requests hold anything that must not get out, and keep [approval for work](#work) on.

Searches use your [search settings](/configuration/web-search), and `off` there means no searches here. A search service of your own on a private address works. With a model that searches by itself through OpenAI or Codex, the same setting decides, but Rho can't mark or count what it finds. It has no say over any other model or service that searches the web unasked.

Pages and search results stay with the channel conversation. Deleting the channel or the bot removes them with it. Files older versions saved in `~/.rho/web-access/` stay on your machine.

## Commands

```bash
rho bot shell agents       # show it, and whether this machine can
rho bot shell agents on    # let the bot run commands in this channel
rho bot shell agents off
```

With it on, the bot can run commands such as `git log`, `git diff` or a script on the Git projects you share with the channel, without asking you. It is off for each bot and channel until you turn it on, also after you remove a channel and add it again. Turning it off counts from the next command.

Everyone who can ask in the channel can have it run what they like. So each command runs in a sandbox of its own, and there is no way to run one without it:

- **It gets a checkout of its own** of each Git project among the channel's folders on this machine, at the commit your folder is on. The checkout has the folder's name, such as `./app`, in an empty folder where the command starts. It never sees your folder itself, so what you didn't commit and what Git ignores is not there. Neither are folders that are no Git project, such as a lead's notes. The bot can still read those with its other tools, as above.
- **It writes** only to that empty folder, which is gone when the command ends. It can change its checkout, and your folders stay as they are.
- **It can't read your other files:** no keys, sign-ins, other projects or Rho's own files. It can read the system's programs and settings:
  - On Linux, `/usr` and all of `/etc` that your account can read. So don't keep a password in `/etc` that every account can read.
  - On macOS, `/usr`, `/System`, `/Library`, `/etc` and Apple's developer tools. It can also tell whether a file it can't read exists, and how big it is.
  - On Windows, the programs that come with it, Git, and settings in the registry. **It can read the environment variables saved for your account**, so keep no keys there.
- **It reaches nothing else:** no internet, no local network, no service on this machine, no other process, and none of your environment variables. On Linux it can use the kernel's key store of your login session, where a few programs keep keys.
- **It ends** at 2 minutes, at 4 GiB of memory, or at more than 512 processes and threads at once. One command runs at a time, for all bots and channels. The bot is told which limit it reached.
  - On Linux, the files it writes are in memory and count there.
  - On macOS, Rho checks memory and processes 20 times a second, so a command can go past a limit for a moment. Threads don't count. Its files are on the disk: one file can take 4 GiB, but many files together can take more until the command ends.
  - On Windows, threads don't count. Its files are on the disk, in `.rho\sandbox` in your home folder, and nothing limits them until the command ends.

**It can read all the Git history of a shared project.** That includes other branches, commits you never pushed, files you deleted, your stashes, and anything you ever staged, even if you never committed it. So a password that was once in any of these can be read. The project's Git settings, hooks and logs are left out.

Some projects can't be checked out: linked worktrees, submodules, repositories without a commit, those that take objects from another one (`git clone --shared`), partial clones that lack files, on Windows those on a network drive, and those in Git's SHA-256 or reftable format. The bot is told which one is missing and why, and gets the others. In a checkout, submodules are empty and Git LFS files are only pointers.

What a command prints can end up in the channel and, with [web access](#web-access) on too, in a search or a web address. A flaw in the system's kernel or in the sandbox could let a command out, so leave it off in a channel with people you don't trust.

Rho builds the sandbox with Microsoft's [MXC](https://github.com/microsoft/mxc), which sends nothing to Microsoft here. A second Rho process runs beside each command and ends it when Rho ends. On macOS, if something kills only that process, the command can go on without limits until it ends by itself, and its folder stays in your temporary folder. On Windows that ends the command too, but its folder stays in `.rho\sandbox`, which you can empty while no command runs.

| | Needs |
|---|---|
| **Linux** | Git in `/usr/bin`, [bubblewrap](https://github.com/containers/bubblewrap), systemd with a user session, and a kernel that lets bubblewrap create user namespaces. Ubuntu 24.04 needs [one more step](#ubuntu-2404). |
| **macOS** | macOS 15 or later, and Apple's command line tools for Git (`xcode-select --install`). |
| **Windows** | Windows 11 and Git for Windows. It was tried on version 26H2. On some others it doesn't work, and `rho bot shell` says so. It needs a prebuilt Rho: one from `cargo install` runs no commands, as its sandbox would report to Microsoft. |

Where something is missing, `rho bot shell` says what, and nothing runs. On Windows, commands are PowerShell's rather than `bash`'s. For folders on a linked machine there is no shell yet.

### Ubuntu 24.04

Ubuntu 24.04 keeps bubblewrap from building a sandbox. Someone with admin rights can allow it for bubblewrap alone, with the profile Ubuntu has for it. Rho never does this itself:

```bash
sudo apt install apparmor-profiles
sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/
sudo apparmor_parser --replace /etc/apparmor.d/bwrap-userns-restrict
```

The first installs Ubuntu's package of extra AppArmor profiles, the second adds the one for bubblewrap to those Ubuntu loads at each start, and the third loads it now. From then on every program on the machine can build sandboxes with bubblewrap, not only Rho. Ubuntu's restriction stays on for all other programs. To undo it, run `sudo apparmor_parser --remove /etc/apparmor.d/bwrap-userns-restrict` and delete that file.

## Message an existing lead

In your own terminal, choose one existing local lead by its full session ID. This doesn't share any files or give the channel access to that session.

```bash
rho bot --id "$BOT_ID" lead agents "$LEAD_SESSION_ID"
rho bot --id "$BOT_ID" lead agents            # check the destination
rho bot --id "$BOT_ID" lead agents --rm       # stop accepting handoffs
```

The lead must accept daemon turns and match the current built-in lead definition. A custom agent called `lead` doesn't count. After an upgrade, a lead that kept older instructions may no longer qualify. Choose another eligible local lead and check the destination again. If the lead is busy or still stopping a turn, the request waits until that turn settles. A queued message hasn't been delivered yet.

With `work` access, mention the bot directly in a new message in the channel: “@Pip, please ask our lead to investigate the failed nightly test. Include the steps we tried.” No command or session ID is needed. The bot can propose a contextual message through `start_work` with `target` set to `lead` and a `task`, instead of naming a project `folder`. It can't choose which lead receives it. The message can be a reply or have attachments, and another bot with `work` access can ask too. An @ in a thread, one written while the bot was offline, a quoted message and history can't request a handoff.

Each bot has its own designation and approvals, even in the same Discord channel. With a single bot you can omit `--id`. As with other Rho approvals, Rho trusts the frontend and operating system account. The approval blocks agent answers, but it does not verify a human at the keyboard.

When approval is required, check the bot's Rho chat for the bot ID, Discord account, channel, local lead ID, original request and full proposed task. Allow once to send it, or deny it. The lead gets the original message and the proposed task, and keeps its existing permissions.

**The lead can send one reply to each message.** It does so on purpose, with a `reply` action that only the lead has, and the bot then posts about it in the channel in its own words. Nothing else the lead writes goes there, whoever it writes to. It can reply after work it handed to other sessions is done, and after Rho restarted. Rho tells the lead that other people read it, so that it leaves out anything private, but nothing checks that: designate only a lead you trust with this.

If the lead never replies, the channel hears nothing more, also when the lead failed. Rho doesn't remind it. A channel keeps its newest 20 messages to the lead that have no reply yet; a reply to an older one is refused. So is one after you change or remove the lead. Messages approved before this version are only delivered.

Changing or removing the destination or withdrawing work access cancels pending requests. If Rho stops during delivery, it won't resend an uncertain message. Check with the lead before asking again.

## Work

A person or bot with **Can start work** can mention the bot directly in a new message in the channel, also in a reply or with attachments. An @ in a thread, or one written while the bot was offline, can't request work. The bot uses one tool, `start_work`, with a task and exactly one destination:

- A `folder` starts new work in a Git project the bot can read for that channel. Use the repository root, not a submodule, linked worktree or lead's notes.
- `target: "lead"` sends the proposed context to the [designated lead](#message-an-existing-lead). The bot is told if the lead replies, and posts about it.

**Require approval for work requests** is on by default for each bot and channel, including existing and newly linked channels. The bot asks in its Rho chat before starting a session or sending the task to the lead. `rho bot approval agents work off` turns that off, and `rho bot approval agents` shows it. In the terminal, press `Tab` in `rho bot chat` to review a request. Check the original message, sender, channel, destination and complete task. Approve just that request or refuse it.

Rho captures the original message when you send it. **Editing or deleting the Discord message does not withdraw the request.** The original is shown for comparison. The worker or lead gets both, but a worker on a linked machine gets only the proposed task.

**Work on a linked machine always asks for approval**, even when the setting is off. Turn it off only if everyone with **Can start work** in that channel may start local work or message the designated lead without that first question. Someone taking over their Discord account can do the same. Changing the setting doesn't grant anyone work access, share folders, choose a lead or approve a Discord post. It cancels pending requests rather than granting them retroactively.

New work runs in a new worktree, in the channel's [default mode](#default-mode), whatever mode your own sessions default to. Unless you change it, that is [**Auto**](/configuration/permissions#auto): a classifier model reviews commands and other risky steps instead of you. A denied step fails and the work goes on. You don't have to be there: where another Auto session would [wait for you](/configuration/permissions#auto), after three denials in a row or twenty in all, a step of the work is denied and told that nobody is there, so it can do without it or say in its last message what it couldn't do. A question that no fallback would answer in time is declined the same way. After twenty denials every step that needs approval is denied, and the third such step ends the work. Once you write in its session, approvals and questions wait for you again. Work on a linked machine still waits for you there, and so does a session that the work starts itself.

The bot’s choice below is for channel work. A [Claude Code daemon session](/subagents/claude-cli#permission-modes) opened in Auto uses Claude’s own classifier instead. Anything Claude still asks waits for you there, even if the work started that session.

Work that would run in Auto runs in **Supervised** instead, where writes and commands wait for your approval, if Auto can't run: you set no permission classifier model, or you chose another runtime than Rho's own for the sessions your Rho chat starts. On a linked machine, that machine's classifier model counts, and work also runs in Supervised if its default mode, or the most it lets this machine use, is stricter than Auto. A linked machine before Rho 3.37 whose sessions default to Bypass doesn't say whether it has a classifier model, so work there runs in Supervised until you update it. One that says Auto without a classifier model can't do the work: its risky steps are denied. The approval names the mode. The work can start, prompt or steer other sessions only in that mode or a stricter one, even after you write in its session yourself. No work starts while you have chosen Plan for the sessions your Rho chat starts. If Plan is only your default mode, no local work starts, but a linked machine goes by its own.

### Default mode

**Default mode** is the mode for new work from a channel. Each channel has its own, and it is **Auto** until you change it:

```bash
rho bot mode agents              # show it
rho bot mode agents supervised   # or allow_edits, auto, bypass
```

| Default mode | Work you ask for | Work anyone else asks for |
| --- | --- | --- |
| Supervised | Supervised | Supervised |
| Allow edits | Allow edits | Allow edits |
| Auto | Auto | Auto |
| Bypass | Bypass | Auto |

"You" is the Discord account that owns the bot's app. Approving someone else's request doesn't loosen it. On a linked machine, work runs in the default mode or in what that machine allows, whichever is stricter, so never in Bypass. [Supervised, Allow edits and Bypass](/configuration/permissions) need no classifier model. Outside Auto, approvals and questions wait for you. Plan isn't a choice, because no work starts in it.

**In Bypass nothing checks a step.** Before you choose it, know that:

- The rules against merging, releasing and sharing secrets are then only instructions to the model.
- Someone who takes over your Discord account, or channel text that misleads the bot, could run commands on this machine.
- With **Require approval for work requests** off, no one sees the request first.
- The session can do whatever your account on this machine can, and that includes changing Rho's settings.

A change counts for new requests. Work you were already asked about or approved keeps the mode its question named. The mode goes back to Auto when you remove the channel and add it again, or when the app gets another owner.

### What work can do and tell

Project safeguards and linked machine restrictions still apply. Rho won't start work where it can't enforce the mode. A linked machine must allow the worktree, which lies outside the project. An existing lead keeps its own mode.

Rho tells the session or lead whether the bot's owner asked, going by the Discord account that wrote the message, never by its name. A request from you counts like a message you write in that session, approvals included. Anyone else's never counts as your approval, and neither does any request for work on a linked machine, which can't check who owns the bot. On this machine, the session also gets the original message, which wins if the bot's task says something else.

Other people in the channel can read a new worker's outcome. Private information can get out with it. If the worker ends without an answer, the bot is told only what kind of end it was, such as cancelled, a time limit, or a provider that needs a new sign-in. It isn't given the error message or anything the worker wrote. You can see those in the worker session. If you write in that session yourself, the bot announces that you took over and hears no more of it.

Until the outcome is told, the bot can say whether the work waits, runs or is being stopped. Anyone with **Can start work** in the channel can @ the bot to stop any work started there. On a linked machine, that works only until the work is sent there, as while that machine is off. After that, stop it in its session. It still can't read the worker session, send it more instructions, or reach a session you took over. A worker that is stopped keeps its worktree and what it changed. Its background commands, agents and pull request watches end too, and so do the triggers it added. Triggers you added stay, but their runs may wait until you next write in the session. Workflows and other sessions it started go on: stop those yourself.

## What it remembers

The bot has one memory, `~/.rho/bot/MEMORY.md`, for your Rho chat and all its channels. It edits the file itself, without asking you, and each turn starts from what it says. Tell the bot in your chat to always do something, or to forget it. You can also edit the file.

The file should stay under 4,096 bytes, about 75 short lines. When it is longer, Rho tells the bot to shorten it. Over 64 KiB, the bot is told only its size.

The bot also keeps a log at `~/.rho/bot/log.md` for your Rho chat and its channels. It writes the file itself, adding a line with the date, time, topic, and outcome whenever something is decided or finished. In your Rho chat it also logs what it promises you, as open until it is done, and brings up what is still open. Long conversations get summarized and lose details, so the bot checks the log to see what was discussed and look up the full conversation later. There is no size limit because the bot only reads the file when it needs to. You can edit it too.

- **What anyone writes in the channel can be read by the bot and end up in its memory or log.** From there it counts in every channel and in your Rho chat. Look into the files when the bot behaves oddly.
- **Whoever can ask can have the bot tell what it remembers.** The bot is told not to note passwords, keys or other secrets. Nothing enforces that.

## Delete it

Run `rho bot remove NAME` to delete a bot. To remove just a channel or disconnect Discord, use `rho bot settings NAME`. The equivalent script commands are:

```bash
rho bot channel rm agents
rho bot rm discord
rho bot rm
```

Each says what it deletes and asks first; `--yes` skips the question.

| Command | Deletes | Keeps |
| --- | --- | --- |
| `rho bot channel rm` | the channel's conversations, earlier ones too, and its folder | the Rho chat and the memory |
| `rho bot rm discord` | that for every channel, and the token | the Rho chat and the memory |
| `rho bot rm` | everything Rho holds of the bot | nothing of the bot |

Sessions the bot started stay, and so does everything on Discord. When something can't be deleted yet, `rho bot list` says why, and Rho tries again, also after a restart. While deletion is pending, you can still use your other bots. [Deleting sessions](/sessions#listing-renaming-exporting-and-deleting-sessions) says what a deleted conversation can leave behind.

## Your duties

You run this bot under your own Discord app, so [Discord's Developer Terms](https://support-dev.discord.com/hc/en-us/articles/8562894815383) and [Developer Policy](https://support-dev.discord.com/hc/en-us/articles/8563934450327) are yours to follow. Among other things, the terms ask for:

- a privacy policy for your app, linked in Discord's Developer Portal
- deleting people's data when they ask, or when you no longer need it
- encrypting what you store

What Rho does with it:

- It reads only the channels you added. What the bot reads there is sent to the provider of the model you chose.
- Conversations are kept as files in Rho's folder on your machine. Rho doesn't encrypt them, so that takes an encrypted disk.
- Deleting a channel's session deletes its conversation from Rho. Rho can't delete only one person's messages.
- The bot's token is kept in Rho's credential store. Removing the bot deletes it.

## From scripts

Without a terminal, `rho bot` lists your bots. `rho bot --json` and `rho bot list --json` print the same JSON document. Keep the ID from that list and put `--id` before the command, for example `rho bot --id "$BOT_ID" set --name Robin`. Renaming a bot doesn't change its ID, and removing it doesn't transfer the ID to another bot. Without a terminal, an ambiguous name gives an error listing the matching IDs.

You can omit `--id` with one bot. Name a channel or an account by its name or its id.

```bash
rho bot add discord < token.txt
rho bot channel
rho bot channel add agents
rho bot access agents john ask
rho bot can-read agents ~/code/shop
rho bot web agents on
rho bot --json
```

`rho bot add discord` exits with `75` when the bot is added but could not connect yet; Rho keeps trying. `rho bot access agents` lists who has access and who else wrote among the last 100 messages.

### In an agent's shell

There, `rho bot` refuses to add or remove a bot, Discord or a channel, to give someone access, to change what needs approval, the mode work runs in, web access or whether the bot runs commands, and to let the bot read a folder. Looking and taking away work. This keeps an agent from being talked into it by something it reads.

It is no sandbox. A command runs as your user, so it can unset `RHO_SESSION_ID`, by which Rho recognizes an agent's shell, or talk to Rho directly. An agent in a plain `rho run`, a hook, and what cron or tmux runs aren't recognized either.
