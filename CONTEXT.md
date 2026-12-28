# agent-history

A unified viewer over the local session history of several coding-agent tools, so a user can find, read, and act on past agent work regardless of which tool produced it.

## Language

### Sources

**Harness**:
A coding-agent tool whose local history agent-history reads: Claude Code, Codex, Droid, OpenCode, or Antigravity.
_Avoid_: Provider, agent, backend, source

**Desktop session**:
A Claude Code Session the Claude desktop app's Code tab lists. Its transcript sits with the terminal's, but the terminal and the app keep separate lists, so a copy into Claude Code goes to one or the other.

**Cowork session**:
A Claude Code Session the Claude desktop app ran in its own virtual machine. It belongs to the Claude Code Harness, but the app owns its files, so agent-history reads it and never changes it, and it cannot be resumed from a terminal. Its Project is the folder the user picked for it in the app.

**Session**:
One continuous interaction between a user and a Harness, stored by that Harness as a single file, mission, or database record.
_Avoid_: Conversation, thread, chat

**Child Session**:
A Session started by a Tool call in another Session (its parent) to run a sub-agent. It is never shown, searched, or mutated on its own: it is reached through its parent, and moves with it.
_Avoid_: Subagent session, sidechain, spawned thread

**Top-level Session**:
A Session that is not a Child Session.
_Avoid_: Root session, main session

**Live Session**:
A Session with evidence of a current writer. When available, its status distinguishes working, waiting for input, idle and open with no known turn state. For Droid and OpenCode, recent activity is an estimate.
_Avoid_: Active session, running session, open session

**Working directory**:
The directory a Session was run in, as recorded by its Harness.
_Avoid_: Path, cwd

**Star**:
A user's own mark on a Top-level Session, kept by agent-history for every Harness and never written into a Harness's storage. It belongs to the Session's Harness and id, so it survives rename, Working-directory moves and archiving, and is not carried over to copies.
_Avoid_: Pin (Codex's own flag), favourite, bookmark

**Label**:
A name and colour the user gives Sessions to find them again; a Session can have any number. Like a Star it is kept by agent-history for every Harness, never written into a Harness's storage, belongs to the Session's Harness and id, and is not carried over to copies. Deleting a Label takes it off every Session and never touches the Sessions.
_Avoid_: Tag (Antigravity's own field), category, folder

**Semantic search**:
Finding Sessions by what they are about rather than by the words they contain, in Swedish and English. Off until the user turns it on; it never sends a Session anywhere.
_Avoid_: AI search, vector search, smart search

**Passage**:
A piece of a Session's prompts and replies, short enough for Semantic search to compare as one unit. A Session is as close to a query as its closest Passage.
_Avoid_: Chunk, snippet (a Snippet is what a search result shows)

**Project**:
The git repository a Session's Working directory belongs to (worktrees count as their main repository), or the Working directory itself when it is not in a repository.
_Avoid_: Group, workspace, folder, repo

### Transcript

**Transcript**:
The ordered sequence of Turns that make up a Session.
_Avoid_: Messages, log, history

**Turn**:
One contiguous contribution by a single role (user or assistant) within a Transcript, made up of Parts.
_Avoid_: Message, entry

**Part**:
One typed piece of a Turn. It can be text, a recorded question and answer, thinking, a Tool call, or a Notice.
_Avoid_: Block, chunk, content item

**Notice**:
A Part recording something the Harness did rather than something said, such as compacting context or a mission's progress.
_Avoid_: Event, system message, status

**Tool call**:
A Part recording one action the assistant asked a tool to perform, together with that action's result and outcome.
_Avoid_: Tool use, function call, tool message

**Tool kind**:
The Harness-independent category of a Tool call: read, search, command, edit, sub-agent, or other.
_Avoid_: Tool type, tool name (the name is the Harness's own label, e.g. `Bash` or `shell`)

**Step group**:
A run of consecutive Tool calls, none of them edits, between two text Parts of a Transcript, presented as one summary of how many of each Tool kind it contains.
_Avoid_: Activity, tool batch, steps
