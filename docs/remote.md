# Remote projects

How Jolt works on projects that are on another computer, starting with servers reached over SSH. This is the plan. The first five of its
[steps](#steps) are done, except for what they say is missing: projects can be on Linux servers, with their files, Git, search, language
servers and terminals.

- [Goals](#goals)
- [Decisions](#decisions)
- [Parts](#parts)
- [Paths](#paths)
- [Protocol](#protocol)
- [Local projects](#local-projects)
- [Connections that drop](#connections-that-drop)
- [SSH](#ssh)
- [Terminals and runs](#terminals-and-runs)
- [Language servers](#language-servers)
- [Several Jolts on one project](#several-jolts-on-one-project)
- [Plugins](#plugins)
- [Security](#security)
- [What to watch out for](#what-to-watch-out-for)
- [Steps](#steps)
- [To confirm](#to-confirm)
- [Sources](#sources)

## Goals

- A folder on a server opens like a local project: the same list, windows, shortcuts and Git support.
- Typing never waits for the network.
- What runs on the server goes on when Jolt disconnects or quits. This matters most for terminals and runs.
- A connection that is lost for a moment is taken up again, without a restart or a reload.

Left for later: Hangar, WSL and Docker, which can use the same worker over another connection, servers with Windows, and
several people who edit one file together.

## Decisions

- **The UI is local, the work is where the project is.** A program on the server, the worker, has the files, Git, search,
  language servers, terminals and runs.
- **The worker does the complex work, and Jolt is as simple as is reasonable.** The worker keeps the data, filters and sorts it,
  and sends what is shown. Jolt does something itself where waiting for an answer would be felt in general use, such as
  typing.
- **Local projects use the same worker and the same messages**, and nothing in Jolt asks whether a project is local. Only
  what carries the messages differs.
- **The protocol is Protobuf messages**, with Jolt's own requests, streams and way to take up a dropped connection. Jolt and
  a worker can be of different versions, [within limits](#encoding-and-versions).
- **Messages say what is wanted, such as "commit these files".** There is no message to run any program or to read any
  file for a feature that has none for its purpose.
- **Every path of a project names its machine.** The standard library's functions for files don't take such a path.
- **The project belongs to the worker, and any number of Jolts can be connected to it.** At first that is one person with two
  computers, later also several people, as with Hangar.
- **Files are not synced.** The server has the only copy. Jolt has the text of open files, unsaved text and the list of
  files.
- **The implementation of the Language Server Protocol is Jolt's**, also the part that lets several Jolts use one server.
- **Jolt contains the workers for Linux and copies them to servers**, over the SSH connection that it has.
- **A plugin has a file that describes it and a part that runs in the worker.** A part for the UI comes when a plugin
  needs one.

## Parts

```text
your computer                  server
┌──────────────────────┐       ┌──────────────────────────────────────────────┐
│ Jolt                 ├─ ssh ─┤ connection ── worker ──┬── git               │
│ windows, editors     │       │                        ├── language server   │
│ worker for local     │       │                        ├── holder: shell     │
│ projects             │       │                        └── holder: run       │
└──────────────────────┘       └──────────────────────────────────────────────┘
```

The remote side is one program with three roles:

| Role | How many | Ends |
|---|---|---|
| Connection | One for each SSH connection | With the connection |
| Worker | One for each version of Jolt in use | Some time after the last connection |
| Holder | One for each terminal and run | With its program |

The worker has to match the Jolt that connects, and each push to `master` makes a new canary, so workers are replaced
often. Terminals and runs have to outlive that, which is why each has a holder.
[Hangar](https://github.com/jolteditor/hangar) does the same.

| Local | On the server |
|---|---|
| Windows, editors, undo, selection | Files, their list, watching them |
| Syntax highlighting (tree-sitter) | Git |
| Unsaved text and its recovery | Search in files |
| Open tabs and layout | Language servers and the plugins that find them |
| Settings of the UI, keymap, themes | Terminals, runs, their environment |
| Which folders are trusted | Settings about programs, such as the path of `git` |

## Paths

A path such as `/Users/me/project` can exist on both computers. If one place in the code forgot that a project is remote,
it would change the local file, without an error. So the compiler has to find these places:

- **A type for the paths of projects** has the machine and the path on it: `MachinePath` and `MachinePathBuf` in `jolt-util`.
  It is used for local projects too. It has the functions of `Path` and `PathBuf` (`join`, `parent`, `file_name` and so on), but
  the compiler refuses it where a `Path` is wanted, so it can't be given to `std::fs` by mistake. `as_local` gives the `Path` of a
  file on this computer, and nothing for one on a server.
- **As text** a path on a server is `ssh://SERVER/home/me/project`, in the settings and in the arguments of a restart
  (`to_stored`). What the user sees or copies is `/home/me/project`.
- **A worker knows no machines.** The messages have a `WorkerPath`: a path on the worker's computer, with the rules of its system:
  separators, whether case matters, and names that aren't valid Unicode, which Linux allows. `PathBuf` follows the rules of the
  computer it runs on, so it would be wrong for a Linux project in Jolt on Windows.
- **In one place each way** a path becomes a worker's (`on_machine`) and a worker's answer gets its machine (`Machine::path`).
  Git's own types keep a `PathBuf`, mostly relative to the repository.
- **Files are reached through the machine**, by messages to its worker.
- **Copying between machines names both.**
- **Jolt's settings, logs, updates and recovery files** are always local and keep `PathBuf`. What is stored for a project
  (recent projects, trust, tabs, recovery) has the machine in its key.
- **A test rejects `std::fs`, `Path::exists` and `process::Command`** in the crates that are for the UI, but for a list of
  exceptions: `only_the_worker_uses_the_disk.rs` in `jolt-worker`.

Missing: paths that the user types in a dialog or a search are taken to be on this computer (`on_same_machine` is for them), and a
worktree on a server counts as a project of its own in the settings (`linked_worktree`).

## Protocol

Three kinds of messages:

| Kind | Examples |
|---|---|
| Request with an answer | Save a file, commit, rebase, list a folder, blame |
| Stream | Search results, output of a terminal, messages of a language server, progress |
| State that the worker keeps up to date | List of files, branch, references, changes, a rebase in progress |

**State is what saves the most.** Opening Jolt's own repository now runs 26 `git` commands, 8 of which ask for the
current commit, and one changed file runs 6. Each would be a round trip. Instead, the worker watches the project and sends
what changed, and the UI reads the copy that it has.

- **A request is completed by the worker.** The steps of a rebase or a commit don't come back to Jolt in between, so a
  lost connection can't leave one half done.
- **What changes something says what it expects.** Saving has the hash of the content last seen. If the file has other content by now,
  nothing is written and Jolt asks, as it does for local files. Saving the same text twice does no harm.
- **Long work can be cancelled**, and has progress. A request that only reads is cancelled once nobody waits for the
  answer. One that changes something is only cancelled by the user, and says what has become of it.
- **A request can be told more after it was sent**, as a language server and later a terminal need. `Said` has the number of the
  request, and arrives in the order that it was sent in, also before the first answer.
- **Messages have a priority** (`sending.rs` in `jolt-protocol`): input and output of terminals are urgent, and answers above 64 KB,
  such as the content of a file, come last. Messages are sent in parts of 16 KB, and others can be sent between two parts. Within a
  priority, the order stays.
- **What is on its way has a limit**, or urgent messages would wait in the buffers of the network. Jolt and the worker measure round
  trips, and send only as much as keeps them at most 50 ms longer than the shortest one, similar to LEDBAT (RFC 6817). Urgent messages
  don't count towards the limit.
- **Messages are compressed** above a small size.
- **Unsaved texts go with a search**, so the worker finds what is in the editor and not what was saved last.
- **A language server hears of a save** after the worker has answered it.

### The Git log

The worker keeps the graph of all commits in memory and up to date, also while no Jolt is connected. It filters, searches,
sorts and collapses it, and finds commits.

- **Jolt watches the log** and is told when it was read again: its references, who the user is, and errors.
- **A view is the log with a filter and an order.** Jolt asks for one and gets how many rows there are, and the first of them. A row
  has the first line of the message, the author, the date and the lines to draw.
- **A view never changes.** Another filter, a click on the graph or new commits make another view. Jolt says which rows it needs to
  find again, such as the selected ones, and gets where they are now. The worker keeps the last 12 views of a project.
- **The next rows are asked for before they are scrolled to.** 1,000 take about 150 KB, or 75 KB compressed.
- **The rest of a message** is asked for when its commit is selected.
- **While disconnected**, the rows that Jolt has can be scrolled. Filters need the worker.

A graph in Jolt was the other choice. Filters would need no answer from the worker, but all commits would have to be sent
first, about 5 MB for 100,000.

### Repositories in the UI

`crate::git::Repository` in `jolt-workbench` stands for a repository of a project. Its operations are requests to the worker, so
they are awaited.

- **`ReadGitInfo` answers what many places show**, in one message: the commit and branch that are checked out, a rebase or merge
  in progress, the branches, the tags and the remotes. Dialogs such as Push and Merge open once they have it.
- **A dialog opens at once if the answer takes less than 20 ms**, as it does for local projects. Otherwise it opens when the answer
  is there. Nothing shows meanwhile, which needs an indicator before the SSH step.
- **What changes the repository is one request for each action of the user**, not for each command of git. The worker does all its
  steps: an update fetches, stashes local changes, merges or rebases, and brings the changes back. The answer says what has become
  of each step, and Jolt makes the notifications from it.
- **The worker asks nothing.** Where the user has to decide, as when local changes are in the way of a checkout, the request ends
  with that as its answer. Jolt asks, and sends another request with the decision.
- **The worker keeps what outlives a request**, such as that local changes are in the stash until a rebase is continued or aborted.
- **Git's messages for the Console** are a request that watches (`WatchGitConsole`), only for the project's repositories.
- **The listing of a folder says which repository it is in**, so `discover()` has nothing to ask for in an open project. If a project's
  first listing takes longer, the Git views read the repository once it is there.

### Files

- **Saves go first.** The worker does what it is asked for after a save once the file is saved. So Jolt can save and ask for a
  commit or a search right after that, without waiting for an answer in between.
- **A document is unsaved until the worker has answered.** The text can be changed in the meantime. The answer then says which text
  the file has, and the document stays unsaved.
- **A tab opens at once**, and shows that it is loading if the text takes longer. What goes to a place in the file waits for the text.
- **Closing a tab, a project or Jolt waits for the save.**
- **A file that changed on the disk is compared with the hash of what Jolt has read or sent**, so Jolt's own saves are not taken
  for changes by others.
- **A command on files is one request with all its steps**: New, Rename, Move, Delete, changing language or encoding, what a language
  server asks for, and applying a patch. The worker keeps what is needed to undo it, such as deleted files, and gives the command a
  number. Undo and Redo name that number. Jolt keeps the changes of texts and the order of the commands.
- **Before an undo Jolt asks what is in the way**, files that have changed since, and puts that to the user.
- **Copying has two requests.** The first says which files are in the way. The second copies, with the user's choice among them.
  Cancel ends the copying, and what was copied stays.
- **Jolt tells the worker to forget commands** that can't be undone any more, or whose project has closed.

### Folders and what changes in them

- **The worker lists folders.** `WatchFolders` answers with what each folder has, and again when that changes. Jolt asks for the
  folders that it shows and keeps a copy (`project_files.rs`), which the Project view, the bookmarks and the editor's tabs share.
- **A listing says what the rows need**: which entries are folders, links or excluded, whether a folder has nothing or a single
  folder in it, and size and time if they are shown. So a closed folder needs no request.
- **Each listing has a version.** `RefreshFolders` names the versions that Jolt has, and is answered with those that differ. Jolt
  asks after its own changes, so that a new file can be selected at once.
- **`WatchDiskChanges` tells what other programs change**, with whether each file is excluded, and what changed in the repository.
- **The worker reads `.analysisignore`, module files and other worktrees**, and marks what is excluded.
- **Scratch files are asked for as a project of this computer**, whichever worker has the project.

### What there is at a path

- **`files.rs` in `jolt-workbench` answers what menus and dialogs ask**: whether there is a file or folder at a path. The copy of the
  listings answers for the project's folders, and the worker for the rest.
- **Without an answer in 20 ms a path counts as a file that exists**, so an action is offered and says why it failed if there is none.
  Checks of a new name wait for no answer either: the worker refuses a name that is taken.
- **Dialogs check their fields again** when an answer comes later, and drop the answers to older questions.
- **Path fields and settings pages** ask through `jolt_ui::files`. The gallery and the tests of `jolt-ui` have one that reads the disk.
- **The worker reads what depends on the server**: `.editorconfig` files, the files that a path in a text leads to, the sizes of
  pictures, and Git's settings for signing.

Jolt still reads some files itself:

- **A worktree's `.git` file**, to know which repository's settings and trust it shares. This is needed before a project opens. With
  servers, the worker tells it when the project is opened.
- **`~` in a path field** is this computer's home folder.
- **Settings, logs, recovery files, live templates and color schemes** belong to Jolt and stay on this computer.

### Search

- **The worker finds** texts in files, files by name, the usages of a name without a language server, and what a replacement would
  write. It has the syntax trees, so it also tells comments and strings apart and colors the lines found.
- **Texts are found a page at a time.** A page ends after so many usages or files, and says after which file the next one starts. Find in
  Files asks for the next page when its list is scrolled to the end, and the Find tool window after its question about too many usages.
- **The worker keeps the lists of files of the last four searches**, so that a page or the next letter typed doesn't read the project again.
- **A scope is described, not listed:** the project's files, those in a folder, tracked files, changed files, changed lines or
  chosen files. The worker works out what is in it.
- **Replacing is planned by the worker and applied by Jolt**, as undo belongs to Jolt. The plan has the hash of each file's
  content, and a file that has changed since is left alone.
- **Names of actions and settings** are found by Jolt itself.

### Encoding and versions

Messages are Protobuf, defined in `crates/jolt-protocol/proto`. `prost` makes Rust types from them, and `protox` compiles
the files, so building Jolt needs no other program. Requests, streams and taking up a dropped connection are Jolt's own.

- **`connection.proto`** has what every connection needs, and the list of features.
- **`shared.proto`** has what several features use, such as paths.
- **Each feature has a file with the list of its requests**, such as `git.proto`, and numbers them itself. One message has any
  request of the feature, `GitRequest`, and one has any answer, `GitResponse`.
- **The messages of a feature** are in files that start with its name, such as `git_log.proto`, and have it in their own
  names, as `ReadGitChanges`.

| Not chosen | Because |
|---|---|
| gRPC | It adds an HTTP/2 stack and a second async runtime to Jolt, and its streams end with a connection. Worth another look if Hangar has to work with the proxies and tools of businesses |
| Cap'n Proto | Its strengths, reading without decoding and its system for requests, would not be used. Needs more code for each request |
| CBOR or MessagePack made from Rust types | A renamed field or a new kind of value can break other versions. The Rust libraries see little work |
| `postcard` | Every change to a message breaks other versions |
| JSON-RPC | Large and slow for file contents, without streams |

The types made from the files stay in `jolt-protocol`. It has other types for the rest of Jolt, and refuses messages that
lack something, so a change in Jolt can't change the protocol by accident.

Over SSH, Jolt brings a worker of its own version. With Hangar the versions can differ, as a business may decide which one
its server has. The same goes for a holder, which can be older than the worker that attaches to it.

- **The first message of each side** has its version, the oldest version that it works with, and the requests that it knows.
- **A new field** needs no new version. A side that doesn't know it ignores it.
- **A new request** is answered with "not supported" by an older worker. Jolt disables the feature and says why.
- **What can't be done like that** raises the version. The newer side adapts to the older.
- **Versions too far apart** don't connect. Jolt says which side needs an update.

How long old versions work is decided when a business needs it. Until then Hangar can keep workers of several versions, and
start the one that fits the Jolt that connects. Before the first release with Hangar, CI compares the `.proto` files with
those of the last release, to find changes that break it.

`jolt-git` and `jolt-lsp` don't depend on gpui, and the UI already calls operations such as `commit` and `blame`, about 150
of them, so they can move into the worker as they are. The settings that they have for the whole process, the path of
`git` and the check for trust, become the worker's. Search and the detection of encodings are in `jolt-text`, which
doesn't depend on gpui either.

## Local projects

The worker for local projects runs inside Jolt. Messages go through a pipe in memory, and are encoded, numbered and decoded
as on any other connection.

| | Carried by | Worker |
|---|---|---|
| Local project | Memory | In Jolt |
| Tests | Memory, with delay and drops | In the test |
| SSH | `ssh` | On the server |

A separate process would also survive a crash of Jolt. It takes more time to start and more memory, and macOS may ask for
access to folders again. As only the pipe would change, this can be decided later. Holders are processes for local projects
too, so terminals outlive a restart of Jolt.

Local projects show neither delays nor mixed-up machines, so:

- **Settings for development add delay and drops** (`JOLT_WORKER_DELAY`, `JOLT_WORKER_DROPS`), for the app and for the tests.
- **A test setup has a worker whose paths don't exist for the UI.** Anything that reaches the disk directly fails there.
- **Times are compared before and after** for opening a project, opening a file, saving, and the status of Jolt's
  repository. Local projects must not get slower.

Code that reads the disk and goes on in the same step has to ask and go on when the answer is there. Until then the UI
keeps what it shows, so that nothing flickers.

## Connections that drop

Each side numbers its messages and keeps them until the other has confirmed them. When a new connection takes up the
session, each sends what the other is missing. VS Code does this too, and most of the times are its:

| | Time |
|---|---|
| Messages are confirmed | With each message the other way, after 1 MB, and at the latest with the next sign of life |
| A sign of life is sent every | 5 s |
| The connection counts as lost after silence of | 20 s, 5 s after sleep, and at once if `ssh` ends |
| Jolt tries again after | 0, 5, 5, 10, 10 s and so on, up to 30 s |
| The worker keeps the session for | 3 hours |

- **`session.rs` in `jolt-protocol` does this**, below the requests, so that neither they nor what uses them know of it. `session.proto`
  has its messages.
- **After sleep, each side checks the connection** with the next sign of life. It knows from the clock, which goes on during sleep,
  while the time for waiting doesn't.
- **What is kept has a limit** of 64 MB while there is no connection. Beyond it the session ends. Terminals add at most
  one update, as the next one waits until Jolt has confirmed it.
- **Any part of Jolt can start from nothing.** If the session is gone, as after a restart of the server, Jolt opens another one and is
  told (`NewSession`). It watches again what it watched, reads the open files, the changes and the log again, and starts the language
  servers.
- **Nothing is repeated without knowing.** If the session is gone, Jolt doesn't know whether a request was carried out. Those that only
  read are sent again, once. For the others Jolt says that the connection was lost, and shows the present state.
- **The worker never uses a number twice**, such as that of a command to undo, also after it started again. So a number from before
  can't mean something else.

| | Terminals and runs | Language servers | Open files |
|---|---|---|---|
| Short drop | Go on | Go on | Can be edited; saving waits |
| Longer drop | Go on | Go on | Read-only; unsaved text is kept locally |
| Jolt quits | See [Holders](#holders) | End after 30 minutes | Open again at the next start |
| Jolt updates | Go on | Start again | Open again |
| The server restarts | End, and Jolt says so | Start again | Are read again |

While disconnected, open files can be read. Other files can't be opened, and search finds nothing.

## SSH

- **Jolt runs the `ssh` of the computer.** The user's configuration, keys, agents, jump hosts and known hosts apply.
- **One `ssh` process for each server carries everything**, including forwarded ports. So one login is enough, servers may
  forbid port forwarding, and connection sharing (`ControlMaster`), which OpenSSH for Windows lacks, isn't needed.
- **Jolt shows the questions of `ssh` in dialogs:** unknown hosts, passphrases, passwords, codes. It passes itself as
  `SSH_ASKPASS`.

Connecting:

1. `ssh` starts `sh` on the server, with a short script.
2. The script reports the system and the processor, and whether the worker with this hash is there.
3. If it isn't, Jolt sends it, compressed, over the same connection. `scp` would need a second login, and some servers don't
   allow it.
4. The script starts it. It finds the worker that is running, or starts one, and passes messages on.

**Where the worker comes from:**

- **Every Jolt contains the workers for Linux x64 and arm64.** So the version always matches, the server needs no internet
  access, and builds from source work too.
- **Workers for macOS and Windows** are for later. Jolt downloads them when they are first needed, checks their signature and
  copies them, so that not everybody has them.
- **A worker is known by the hash of its content.** A new Jolt whose worker is the same as before sends nothing. For this, the
  same code has to give the same file in each build.
- **A setting to download on the server** can follow, if copying is too slow for some.

The worker is a static Linux program, so the version of the system's C library doesn't matter.

**What is there now:** the worker's program (`jolt-worker`), Jolt's side of a connection (`jolt-remote`) and one connection for each
machine that has an open project (`jolt-workbench/src/workers.rs`). Servers are kept in `servers.json`. What the UI has for them is in
[features.md](features.md#projects-on-a-server).

- **The folder of a worker** is `~/.jolt/workers/HASH`, which only the user can open. It has the program, its log and its socket.
- **The worker has the environment of the user's login shell**, as Jolt has on macOS. `ssh` starts programs with hardly any variables.
- **It runs until the user stops it** with Stop Jolt on Server in the server's menu, which also ends all terminals and the workers of
  other versions. After an update of Jolt, another worker is started, and the old one ends within two minutes once it has no session.
- **A session lasts up to three hours without a connection**, see [Connections that drop](#connections-that-drop). When Jolt quits or
  disconnects, it says so, and the session ends at once.
- **Workers that weren't started for 30 days are deleted** when another one starts.
- **No folder is trusted until Jolt says so.** Jolt tells each worker which folders of its machine are trusted (`TrustFolders`), before
  anything else, after every change and again after a new session. The worker decides with it, also for worktrees. A folder is
  trusted while one of the connected sessions trusts it.
- **What a startup file prints** on the server before the script runs is skipped.
- **`ssh` starts Jolt for each question** (`SSH_ASKPASS`). That one passes the question through a socket to the Jolt that runs.
- **Passwords and passphrases are kept until Jolt quits**, once a login with them has worked. One that is asked for a second time in a
  login was wrong and is forgotten. Codes and other questions of the server are always passed on.
- **A dropped connection is made again** after 0, 5, 5, 10, 10, 10, 10, 10 and then every 30 seconds. After a refused login, a host key
  that doesn't fit or a cancelled question, Jolt waits for the user, as it does if the first connection fails.
- **Messages have their length before them.** One of more than 1 GB ends the connection.
- **The worker makes files with the umask of the user's login shell.** Only its own folder is private.
- **`connect` copies with plain reads and writes.** Rust's `io::copy` uses `splice` on Linux, which held an answer back until the next
  message came, up to 18 seconds later.

`packaging/worker.sh` builds the workers, with Zig as the compiler of C code for both processors, on a Mac and in CI. The version is in
`packaging/zig-version`. The same code gives the same file in any folder. The build of Jolt takes in the files of the folder that
`JOLT_WORKERS` names. A Jolt that was built without them reads them from that folder when it runs.

**Reconnecting is a new login.** With a key or an agent nobody notices. Jolt keeps a password in memory until it quits. A
code from a second factor has to be entered each time.

## Terminals and runs

A holder has the terminal's shell and its emulator, which follows the output and knows what is on the screen. Jolt gets the lines that
changed and draws them. It has no emulator. In the code, the holder is the *process of a terminal* (`crates/jolt-worker/src/terminals`).

```text
Jolt                      worker             holder
keys, mouse, size  ────►  passes on  ────►   shell ──► emulator (libghostty-vt)
draws the lines    ◄────  finds links ◄────  changed lines, cursor, title, progress
```

| | Sent by the server | Emulator |
|---|---|---|
| IntelliJ, VS Code | The program's output, after a snapshot | On both sides |
| mosh | What changed on the screen, no older lines | On both sides |
| WezTerm's server | The numbers of the changed lines, and lines on request | On the server |
| **Jolt** | Changed lines, and older lines on request | On the server |

IntelliJ considered lines too, and decided against them: its client already had an emulator, and lines cost more the larger the screen
is. For Jolt they have these advantages:

- **A holder can be older than Jolt.** A snapshot can only be read by the same build of the emulator. Lines are messages, see
  [Encoding and versions](#encoding-and-versions).
- **Several windows can show one terminal.** With IntelliJ, the newest takes it from the others.
- **Much output doesn't hold anything up.** Jolt gets the latest screen, and what was on it in between is left out. The program never
  waits for a slow connection, and Ctrl+C shows its effect after one round trip.
- **Programs get answers while nobody is connected.** Some ask the terminal for its size or colours, and wait.

### Lines

- **A line is what a program ended with a line break.** Jolt wraps it at the terminal's width (`TerminalEmulatorOutputProjector`), so
  lines that Jolt has stay valid when the size changes.
- **Lines are numbered** from the start of the terminal, and a number is never used again. If the oldest lines are dropped, or a program
  clears the scrollback, the first number increases.
- **Very long lines are split** after 100 rows of the scrollback, and marked as continued.
- **The alternate screen**, which vim and less use, has its own numbers from 0 and no scrollback.
- **A change is sent as small as possible:**
  - The holder remembers what each window has, and compares. Of a line it sends the part that differs, so a typed letter costs a few
    bytes.
  - If lines moved, as when scrolling in vim, it sends by how much, and the new lines.
  - With much output, lines that have already left the screen are skipped. The update has their numbers, and Jolt requests them when
    they are to be shown.
- **An update goes out at once if none went out in the last 20 ms**, which is IntelliJ's interval, and otherwise after that time. The
  next one waits until Jolt has taken the one before.
- **Programs can hold back the screen** while they draw (mode 2026). The holder waits for the end, up to a second.

### Older lines

- Jolt gets the screen and the 1,000 lines above. It asks for more when the user scrolls towards them, and keeps what it has.
- The scroll bar has the right size from the start, as each update has the numbers of the first and the last line.
- While the user reads older lines, the view stays in place.
- The holder searches, and gives the text for copying, as Jolt may not have all lines. A selection is kept as numbers of lines and
  positions in them.
- How much is kept is a setting, with IntelliJ's default of 10 MB for each terminal.

### Typing

On a slow connection, Jolt shows a letter before the server answers. IntelliJ does the same (`TerminalTypeAhead`), and compares what it
assumed with the lines that come.

- **Only above 30 ms**, the value of VS Code. Below, nobody notices the delay.
- **The letters are fainter** until the server has confirmed them.
- **Only at a prompt**, where a letter nearly always appears as typed. On the alternate screen Jolt waits for the server, and also if
  there is text after the cursor, such as a suggestion of the shell.
- **Not for passwords.** The holder sees that the program has turned off the echo, and tells Jolt.
- **Keys go first**, before files and search results on the same connection, and so do the lines that answer them, see
  [Protocol](#protocol).

Jolt sends keys, not their escape sequences. The sequence for a key depends on modes that the program has set, which the holder knows.

### Holders

- **One terminal, one process**, so that a fault ends one terminal and an update of the worker ends none. The worker passes messages on.
- **The process runs the program that contains the worker**, so the worker's program on a server, or Jolt, with the argument
  `--terminal-process`. The request comes through its standard input. `~/.jolt/terminals` has a socket for each, named after the
  terminal's ID. Workers of all versions use this folder.
- **The PTY** is opened with `rustix`. Windows needs ConPTY and named pipes, and has no terminals until then.
- **The process ends with the shell.** Closing a terminal sends SIGHUP to the shell and to the program in the foreground, and SIGKILL
  after a second.
- **A terminal can have a time limit**, which counts while no worker is connected to it. The worker inside Jolt starts terminals with 5
  minutes, and stays connected to them also if their project isn't loaded. The worker on a server gives no limit. What Jolt asks when a
  project is closed depends only on this limit (`terminal/closing.rs`), not on where the project is.
- **The size is that of the window last typed in**, also its colours and the size of a character, for programs that ask.
- **The clipboard:** what a program copies (OSC 52) goes to the Jolt last typed in. Programs can't read the clipboard, as in IntelliJ.
- **Images** are off at first, as in IntelliJ.
- **A run is started by its settings:** command, folder, environment. It belongs to the server, and has output, an exit code and can be
  stopped. If it ends while Jolt is away, Jolt says so at the next connection.
- **Some servers end all programs of a user who logs out** (`KillUserProcesses` of systemd). Where systemd is available, holders run as
  a service of the user. Where programs would still end, Jolt says so when the first terminal opens. *Not done yet.*
- **Local terminals and runs use holders too.**

### Emulator

`libghostty-vt`, the emulator of Ghostty without its window (MIT), is what IntelliJ's terminal uses. The crate `jolt-emulator` is a
wrapper around it, ported from IntelliJ's (`plugins/terminal/emulator`). Only the holder needs it.

- **Zig builds it from source** in the version that `crates/jolt-emulator/ghostty/build.zig.zon` names, with its hash. Zig keeps the
  source and what it built, so this takes a minute once. Building Jolt needs the Zig that `packaging/zig-version` names.
- **The bindings are small and written by hand.** A test compares sizes, positions and values with what the library says about its
  types (`ghostty_type_json`).
- **The library isn't used outside the crate**, so another emulator, or one for tests, can take its place.
- **It gets the same key events on all systems.** Built for macOS, it treats Alt as the Option key. The keyboard belongs to Jolt's
  computer, not to the server, so Jolt says whether Alt typed the character.

### What it costs

| Drawback | What Jolt does |
|---|---|
| Each feature of terminals needs messages | They are added one at a time. An older holder lacks the newer ones |
| The holder compares lines for each window | It does so at most 50 times a second, and only for changed lines |
| Older lines can't be read while disconnected, unless Jolt has them | Nothing |
| Local terminals pack and unpack lines | Comparing and packing a full screen takes under 1 ms. Unpacking wasn't measured |

Bytes sent for recorded output, on a screen of 120 × 40 (`crates/jolt-emulator/examples/update_sizes.rs`):

| | Output | Updates, no delay | Updates, 200 ms delay |
|---|---:|---:|---:|
| Typing 21 letters at a prompt | 211 | 495 | 228 |
| Scrolling 100 lines in vim | 20,225 | 13,674 | 11,105 |
| Scrolling 15 pages in vim | 48,601 | 43,968 | 43,041 |
| `cargo check` | 6,268 | 5,606 | 3,182 |
| `cat` of two source files | 206,383 | 60,563 | 60,563 |
| `yes` for 2 seconds | 203,663,115 | 48,104 | |

Skipped lines aren't included, as they are only sent on request.

Time from typing a letter until its line arrives, on a Mac with a simulated connection (`time_until_a_letter_shows` in
`crates/jolt-worker/tests/terminals.rs`):

| Round trip | Bandwidth | Idle | First letter while a file of 20 MB is read | Later letters | First letter without priorities |
|---|---|---:|---:|---:|---:|
| 0 ms | unlimited | 1 ms | 24 ms | 1 ms | 44 ms |
| 200 ms | 100 MB/s | 205 ms | 375 ms | 203 to 219 ms | 435 ms |
| 200 ms | 5 MB/s | 208 ms | 393 ms | 203 to 276 ms | 4,237 ms |

The limit takes some speed from large transfers over long distances: the file takes 5.1 s instead of 4.3 s in the last row. Without
delay it takes 58 ms instead of 86 ms.

A terminal takes 100 MB of output in 0.6 s with lines of 60 characters, and in 1.6 s with lines of one.

## Language servers

The worker starts the server that a plugin found. The Language Server Protocol lets a server be initialized once, by one
client, and that client is the worker. Each Jolt speaks the protocol with the worker, which

- answers `initialize` with what the server answered to its own,
- gives requests from several Jolts different numbers, and each answer to the one that asked,
- keeps what the server registered, the open files with their text, and the diagnostics, for a Jolt that comes later,
- closes the files that only a Jolt that left had open,
- answers questions of the server itself where it can, such as for settings, and passes those that change files to the Jolt
  whose request led to them.

**Jolt has the whole implementation.** `jolt-lsp` has a half for the worker (`RunningServer`) and one for the UI (`Client`). No other program or library for sharing servers is used. [lspmux](https://codeberg.org/p2502/lspmux) shows
that sharing works, but drops the questions of the server, and its code is not a source for ours.

**What is there now** serves one Jolt:

- `ListLanguageServers` gives what the plugins know of their servers, such as the patterns of their files.
- `RunLanguageServer` finds a server and runs it until Jolt cancels the request, as it does when the project is closed. Messages of the
  protocol go both ways. The worker only changes the numbers of requests. If the server isn't there, the answer says how to get it.
- `InstallLanguageServer` runs the command that the plugin gives. Jolt names the server, never a command.
- The worker initializes and ends the server, answers its questions about settings and folders, keeps the files that it wants to hear
  of, and tells it of changes on the disk from its own watching of the project.
- Jolt decides when a server starts, whether it starts again after a crash, and what the user is told.

**A server waits for 30 minutes after Jolt has left**, and the next Jolt that asks for it takes it over. So the project isn't indexed
again after a restart of Jolt.

- When Jolt quits, it doesn't cancel its requests, but ends the session. From that the worker knows that Jolt left.
- The worker then closes the files that Jolt had open, cancels its requests, and answers the server's open questions. Meanwhile it
  goes on telling the server of changes on the disk.
- The next Jolt gets the answer to `initialize`, the diagnostics and the progress that the server has reported so far.
- A server that would now be started in another way, such as with other settings, is stopped, and a new one started.
- After an update of Jolt, another worker runs, which starts its own servers.
- `Settings::language_servers_kept_for` has the time. For local projects it is zero, as their worker ends with Jolt.

Sharing a server between Jolts that are connected at the same time follows later, without a change to the UI. Until then each has its
own. That also goes for a Jolt that crashed or lost its connection for good: its session keeps the servers for up to three hours.

## Several Jolts on one project

The same user of the server may be connected from two computers, and an environment of Hangar may be used by several people.
So no part of the worker assumes that there is one Jolt: state goes to all that have the project open, and each request is
known to be from one of them.

| Shared, in the worker or on the disk | Each Jolt's |
|---|---|
| Files, branch, changes, a rebase in progress | Open tabs, layout, settings |
| Terminals and runs | Unsaved text and undo |
| Language servers | Which folders are trusted |

- **The same file in two Jolts:** each has its text. Once one saves, the other reads the file again, or asks if it has
  unsaved text, as for any change on the disk. Jolt saves when it loses the focus, so this is rare for one person.
- **Git:** the worker does one operation on a repository after the other. If one Jolt changes the branch, all see it.
- **Terminals and runs** are listed in all. Any can type or stop them, and a terminal has the size of the Jolt that last
  typed in it. So work can be continued on another computer.
- **Closing a project** ends nothing while another Jolt has it open.
- **Language servers know one text for each file.** Before the worker passes on a request about a file, it gives the server the
  text of the Jolt that asks, if that differs. Diagnostics go to those whose text they are for. If two people type in the
  same file at once, this is slow. Errors in other files may come from what the other has not saved.
- **Two versions of Jolt** have two workers. They share files, Git and terminals, but no language servers.

**One user of the server is one user.** Two people who sign in as the same one can read each other's files and terminals, and
use an SSH agent that the other passes on. Jolt can't separate them. Separate users of the server have separate workers.

Later, for several people:

- **Names:** who is connected, who has a file open, who types in a terminal. Connections have a name from the start, so that
  this needs no change to the protocol.
- **Rights**, such as to look but not to type. They need a server that knows who somebody is, as Hangar's does.
- **Editing one file together.** Then the worker has the text of the file and Jolts send their changes. For files with a
  language server, it already gets each change.

## Plugins

The plugins run in the project's worker, which starts what they find. A plugin gets a `plugin.toml` with step 4, with what Jolt has to know before it runs any of the plugin:

```toml
id = "rust"
name = "Rust"
description = "Rust support through rust-analyzer."
permissions = ["run-programs", "download"]

[parts]
worker = "worker.wasm"
```

- **The worker part runs in the project's worker.** It has the four functions of today. `servers` is called when a project
  opens, the others only in trusted projects. Language servers stay out of the file, as finding them needs code.
- **It is sent to a server like the worker**, by its hash. Jolt's build already compiles plugins for other processors, so
  the server needs no compiler.
- **A UI part (`ui`) is planned for, but not built.** It would run in Jolt, have no access to files or programs, and talk to
  the worker part by messages. It can't wait for an answer, and has to work while disconnected. Lists, tables and forms
  need none: the worker part sends the data and Jolt draws it.
- **Worker plugins keep nothing between calls.** Jolt stores any state they need between invocations.
- The [Markdown plugin plan](markdown-plugin.md) proposes persistent client instances with disposable caches.
  The first client-only plugin needs no worker part and ships with the client.
- **Settings and file types may join the file** when there is a use for them.

The nine compiled plugins are about 2 MB. What running them adds to the worker is to be measured.


## Security

- **What the server sends is not trusted.** A server that was broken into must not get at the user's computer. The worker
  can't make Jolt start programs, open links, read files or read the clipboard. Sizes and paths are checked.
- **A remote folder has the same question of trust as a local one.** The worker runs neither Git nor language servers nor
  plugins that start programs before the answer, whatever Jolt asks for.
- **The worker listens on a socket that only the user can open**, never on a port.
- **Forwarded ports are opened by the user**, on `localhost`.
- **The SSH agent is passed on only if the user turns it on for a server.** Git needs it there to push with the user's keys
  and to sign commits. Whoever administers the server could use the keys while Jolt is connected. The worker gives programs
  one address for the agent that stays the same over reconnects.

## What to watch out for

- **File watching on Linux** needs a watch for each folder, and the system limits them (`watched_folders.rs`). Excluded folders such as
  `target`, other worktrees and Git's objects have no watch, unless the Project view shows them: Jolt's own source takes 700 instead
  of 6,000. Without a watch, because the limit is reached or because other computers can change a network drive, the worker looks at a
  folder every 5 seconds, or less often if looking takes long.
- **Large projects:** ignored folders are listed only when they are expanded.
- **Features that belong to the user's computer:** Open In, Reveal in Finder, dropping files from Finder, and the clipboard.
  Each needs an answer for remote projects: copy the files, or leave the item out.
- **The window waits up to 20 ms for a branch that it is about to draw** (`workers::in_time`). It must not wait for a server.
- **Clocks differ** between machines, so times of files are compared only on the server.
- **Sleep** looks like a long drop.
- **Other work goes on in `master`.** The path type touches most of `jolt-workbench`, so it is merged in small parts.

## Steps

Each step, and each feature in the second, is merged once it works.

1. **Foundation.** The path type, messages, the pipe in memory and a worker in Jolt, with the branch and the changes of a
   project going through them. Done when the tests also pass with delay.
2. **Features, one at a time:** Git, reading and saving files, commands on files and patches, the list of files and
   watching, search, and language servers with their plugins. Done: the UI crates no longer use the disk or start programs for projects,
   and local projects are as quick as before.
3. **Taking up a dropped connection.** Done: the tests pass with connections that drop after a few messages, and Jolt gives the same
   pixels with them.
4. **SSH.** The workers for Linux in each package, `plugin.toml` and sending plugins, connecting, questions in dialogs, Add Server, choosing a folder, and the
   states of a server in the list, as designed. Done, except for sending plugins: it follows once plugins can be installed.
5. **Terminal tool window**, local and remote. Done when a terminal survives a drop, a restart of Jolt and an update. In parts:
   1. The emulator and its wrapper.
   2. Lines, their messages and holders, with the measurements. Done, except on Windows.
   3. The tool window: drawing, keys, mouse, tabs, scrolling, selection, search and renaming. Done.
   4. What the shell reports about commands: done. Closing terminals: done. Links: done. The terminal's process looks for paths in a line,
      as it knows the shell's folder and the files. Jolt asks when the mouse is over the line. Local echo on slow connections: done.
6. **Runs and forwarded ports.** Postponed.

Afterwards: macOS as a server, language servers that several Jolts share, Hangar, WSL and Docker, Windows as a server.

## To confirm

| Question | Proposed |
|---|---|
| How long do language servers on a server run without a client? | 30 minutes |

Decided on 31 December 2026, as values to start with:

- Files can be edited for 30 seconds after a connection dropped, then they are read-only.
- Servers with Linux on x64 and arm64 come first.
- The SSH agent isn't passed on, unless the user turns that on for a server.
- On a server, the worker, terminals and runs have no time limit. They keep running when Jolt quits or disconnects, until the user stops
  them. The menu of a server gets an action that stops the worker and its terminals. After an update of Jolt, the old worker ends once it
  has no clients.
- Closing a project on a server asks whether to keep or end its terminals if a program is running in one.
- On this computer, terminals end when their project is closed or Jolt quits. Jolt asks first if a program is running. They keep running
  over an update, a restart or a crash, for at most 5 minutes without Jolt.

| Worker for Linux | x64 | arm64 |
|---|---|---|
| Size | 35 MB | 36 MB |
| Compressed with gzip, as it is in Jolt | 7.1 MB | 6.7 MB |
| With the emulator of terminals | | 7.8 MB |

20 MB of a worker are the tables of the grammars that search uses, which compress well. The plugins' runtime takes less than 1 MB.

## Sources

- VS Code: [numbering and confirming messages](https://github.com/microsoft/vscode/blob/main/src/vs/base/parts/ipc/common/ipc.net.ts),
  [reconnecting](https://github.com/microsoft/vscode/blob/main/src/vs/platform/remote/common/remoteAgentConnection.ts),
  [terminals](https://github.com/microsoft/vscode/blob/main/src/vs/platform/terminal/node/ptyService.ts),
  [where extensions run](https://code.visualstudio.com/api/advanced-topics/remote-extensions)
- IntelliJ: `platform/eel/docs` in `intellij-community`, about its agent for other machines, and
  [plugins in two parts](https://plugins.jetbrains.com/docs/intellij/split-mode-feature-development.html)
- Zed: [how its remote development works](https://zed.dev/blog/remote-development) and
  [its documentation](https://zed.dev/docs/remote-development). Only these pages, as the code is under the GPL.
- Hangar: [its agent](https://github.com/jolteditor/hangar/blob/main/docs/architecture.md)
