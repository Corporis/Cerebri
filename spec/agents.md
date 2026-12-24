# Agents

Three ways, kept apart. **Work** is the main one: it uses the subscriptions people
already have.

| | Who calls whom | For |
|---|---|---|
| **Work** | Codex or Claude Code collects waiting captures from Cerebri | describe, tag, sort, summarise, find duplicates and relations, in the background |
| **Find** | an agent calls Cerebri over MCP, the command line or the API | search the library from Codex, Claude Code or a script |
| **Describe** | Cerebri calls a model | the same work without an agent app; turn a sentence into conditions; answer questions about the library |

**Subscriptions come first.** Cerebri offers, in this order: Claude Code on the
person's Claude plan, Codex on their ChatGPT plan, then an API key or a local
model as an option. Nothing asks for a key while a subscription is connected.

Text recognition is none of these. It runs on this Mac and needs no agent.

## What providers allow

Read on 2026-12-16. Check again before release.

| Way | Describe | Work and Find | Why |
|---|---|---|---|
| ChatGPT plan, through the installed Codex | **Yes**, with Codex's own sign-in | Yes, Codex as MCP client | Allowed for local and open-source apps, never for commercial or hosted services. [3] |
| Sign in with ChatGPT | Later | – | OpenAI recommends moving to it, also for open-source, locally run apps. In preview; needs a registered app. [1] [2] |
| Claude plan (Free, Pro, Max, Ultra) | Not used | **Yes**, the person's own Claude Code | Third-party apps may not offer Claude.ai login or route requests through plan credentials for their users. [4] |
| Claude API key | Yes | Yes | The documented way for products. [4] |
| OpenAI API key | Yes | Yes | |
| Local model | Yes | Yes | An address with an OpenAI-compatible interface |

In **Work** and **Find** the person sets up and runs their own agent, signed in
the way its maker provides, and it calls Cerebri. Cerebri starts
nothing here. The adapters that do start Codex or Claude Code, and their limits,
are in [indexing.md](indexing.md#providers).

Plan limits assume ordinary, individual use [4], so batches are small and a
backlog is worked through over time.

Cerebri never reads `~/.codex/auth.json`, Claude Code's credentials, or any
other app's sign-in. If Cerebri is ever sold or hosted, the ChatGPT row needs
OpenAI's approval first.

1. <https://developers.openai.com/siwc/token-sharing-open-source.md>
2. <https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations.md>
3. <https://developers.openai.com/codex/app-server.md>, Auth endpoints
4. <https://code.claude.com/docs/en/legal-and-compliance.md>, Authentication and credential use

## Work: captures handled in the background

```text
capture -> saved -> text read -> task waiting
                                     |
      the agent's own schedule: every N minutes, if anything waits
                                     |
   claim_tasks -> read text, look at image -> submit_result -> suggestion
```

Cerebri keeps the queue; the agent comes to it. Saving and text recognition never
wait for an agent. With the Mac asleep or the agent closed, tasks stay in the
queue.

### What starts the agent

| Agent | How | Must be open | Shortest interval |
|---|---|---|---|
| Codex | Scheduled task in the ChatGPT desktop app [5] | the app | to be checked |
| Claude Code | Local scheduled task in the desktop app [6] | the app | 1 minute when Claude sets it, 1 hour in the form |
| Claude Code | `/loop 15m /organize-captures` in a terminal [7] | the session | 1 minute |

So captures are handled within minutes, not at once. Claude Code channels could
announce a capture as it arrives, but are a research preview; not planned.

The suggested interval is 15 minutes. An empty run still uses a little of the
plan, so the skill asks for tasks first and stops if there are none.

### Which model

Routine captures need a small model, which also spares the plan. The skill for
Claude Code asks for Haiku and the one for Codex for Luna, where the plan offers
them; otherwise the agent's own choice is used. Tried on 2026-12-16 with two drawn
samples: the skill on Haiku described both in 13 seconds.

### The queue

| Tool | Does | Scope |
|---|---|---|
| `claim_tasks` | hands out up to 10 tasks to one agent for 15 minutes | `tasks:work` |
| `get_task_image` | the image, if the user allowed it | `tasks:work` |
| `submit_result` | stores the result as suggestions and closes the task | `tasks:work` |
| `release_task` | gives a task back, with a reason | `tasks:work` |

- A claimed task is hidden from other agents, so Codex and Claude Code can both
  be set up without doing the same work twice.
- A claim that runs out returns to the queue. After three it stops and shows in
  the Inbox as needing attention.
- Sending the same result twice changes nothing. A result for a claim that ran
  out is refused.
- Results must match a schema: title, description, category, tags, summary,
  possible duplicates, related items with the reason, and key points with the
  text they came from.
- All of it arrives as suggestions. Nothing is merged, moved or deleted.

### Permission for images

Asking each time cannot work in the background, so this is a separate choice,
**off** until the user turns it on: "Let Codex see new captures" (or Claude Code).

- It covers captures taken after it was turned on, not the older library.
- Without it, tasks carry the recognised text only, and the agent can still sort,
  tag and summarise from that.
- Folders kept from agents never become tasks.
- Pause stops handing out tasks at once. The Inbox shows how many wait, which
  agent works on what, and what was sent.

### Adding Cerebri to an agent

The agent adds Cerebri, not the other way round: `codex mcp add cerebri -- …/cerebri mcp
--as codex`, or `claude mcp add`. So Settings has nothing about it. The first `cerebri
mcp --as …` makes that agent's token, in a file only the user can read. Revoked in
Settings, it stays out until its file in the data folder's `agents` is deleted.

`skills` holds texts for either agent, which the user can copy to its own folder:

| Skill | Does |
|---|---|
| `organize-captures` | works through waiting tasks; the one to schedule |
| `find-image` | finds an image from a description and says why it matches |
| `library-checkup` | duplicates, broken links, wrong categories |
| `distill-knowledge` | relations and key points, with sources |

5. <https://developers.openai.com/codex/automations.md>
6. <https://code.claude.com/docs/en/desktop-scheduled-tasks.md>
7. <https://code.claude.com/docs/en/scheduled-tasks.md>

## Describe

Optional, for people without an agent app or who want results right after each
capture. Off until a model is chosen in Settings. Then every image is described once,
the newest first and never while a capture waits, since questions are answered from the
descriptions. "Describe every image" can be turned off; then only what was saved on
purpose, or is selected, goes to the model. Items kept from agents never do. The
interface says who receives the images.

One interface, three providers: ChatGPT sign-in, API key, local model.

```text
understand(image, recognised text, known tags) -> the AI result in indexing.md
parse(sentence, today)                     -> { subjects[][], without[], kind?, from?, to?, color? }
chat(question, conversation, items, counted) -> { look_for?, reply, sources[] }
```

- The answer must match a JSON Schema. Anything else is a failed job.
- The model gets no tools, files or network. The worst a hostile image can do is
  a wrong description, and that is stored as a suggestion.
- The image is scaled to 1568 px on the long side and stripped of metadata.
- `parse` sends the sentence only. Cerebri writes the query from the answer, in the
  language of the search field (`query.rs`), where the user sees and changes it. Without an agent the words are searched as
  they are.
- `chat` is the box that floats over the bottom of the library (`chat.rs`). Code does
  what code can; the model reads a few chosen pieces and writes the answer.

```text
saved:     image -> text read here -> described once by the model -> index
asked:     question
             -> rules read its days, kind, colour, subjects and other words for them
             -> several searches, strict to loose, merged by rank (RRF)
             -> images without a description get one now, at most 3
             -> the parts of each item that fit the question; for whole days, counts
             -> the model answers, naming the items
                  or gives better conditions, once -> searched again -> answers
```

- The rules (`chat/reading.rs`, `chat/days.rs`) know the usual ways to name days in
  Chinese and English, and `chat/words.txt` holds words that mean the same.
- A question gets at most 12 items, the open one and those the last answer named
  first, with 1,500 characters of each text. One about whole days, such as "what did I
  do today", gets up to 40, with less of each, and what was counted: items by day, kind
  and application. The model does not count.
- An item goes along as its title, time, note, tags, description, text, and the
  application and window it was saved from, never an id. An image is answered about by
  its description, which stays in the index, so none is looked at twice. Only the open
  item is attached as an image, for questions about details.
- If no search finds anything and no day was named, the model gets the newest items
  instead, and is told so.
- `rules_find_what_a_question_is_about` asks questions in both languages of a small
  library without a model. A question that finds the wrong thing is added there first.
- Up and Down in an empty box go through the questions asked before, as in a shell, until
  the window closes. In a question being written they move the caret first.
- An answer says what was found and adds no reservations. Below it a button narrows the
  library to the items that fit the question; they are not shown a second time in the box.
- The box lists each step as it is done and the one that runs, with its seconds, and
  shows the reply while it is written. With the answer the steps fold into one line.
  Codex and the API providers stream; Claude Code gives its answer at once.
- One Codex process (`codex app-server`) answers all questions, also several at a time,
  and ends after fifteen minutes without one. Each question has a thread of its own.
  Codex connects to the model when a thread opens; that and starting take seconds. So
  the process starts, and a thread for each of the two kinds of question opens, when the
  box gets the focus, or the window during a conversation. The next one opens when one is used. Stopping an
  answer interrupts its thread only. After a failure the process is replaced.
- Items kept from agents are never sent, also when one is open; the box then says so.
  Sources are numbers that Cerebri turns back into items, so an answer cannot point
  to something that was not given. The box names who receives the text.
- The conversation is kept in the window only, and is gone when that closes.
- Each call records provider, model, time and tokens. The monthly limit counts
  questions, since prices change, and stops new ones when reached.

## Find

`cerebri mcp` speaks MCP over stdio and calls the public API with its own token.

| Tool | Returns | Scope |
|---|---|---|
| `search_items` | items with title, date, folder, where it matched, snippet | `items:read` |
| `get_item` | metadata, note, tags, description, text in image | `items:read` |
| `list_recent_items` | newest items, or one day | `items:read` |
| `request_original` | an approval to wait for, never an image | `originals:request` |
| `get_original` | the image, once allowed | `originals:request` |
| `suggest` | adds a description or tags as suggestions | `suggestions:write` |

No tool deletes, edits or changes settings. `create_item`, annotations and
collections from the original brief come with phase F.

### Seeing an original

```text
agent: request_original(item, reason)  ->  approval "pending"
user:  Allow Once / Don't Allow        (in Cerebri; closing the window means no)
agent: get_original(item, approval)    ->  image, once, within 5 minutes
```

- The request returns at once. MCP clients give up on slow tools (Codex after 60
  seconds by default), so the agent asks again instead of waiting.
- An unanswered request expires after 10 minutes and counts as no.
- The reason is the agent's own text and is shown as a quotation.
- Thumbnails count as images. Search results carry none.

### Folders kept from agents

Items in them are left out of results, counts and `get_item`, which answers "not
found", the same as for an item that does not exist.

### Hostile content

Text from a saved page or image may try to instruct the agent. MCP results put
it in fields named as untrusted content, and no tool has an effect beyond
reading and suggesting. Cerebri cannot control what else the agent is allowed to
do in its own app; the documentation says so.
