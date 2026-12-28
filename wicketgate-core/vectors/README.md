# Test vectors

Recorded decisions, one JSON object a line. They keep the engine the same everywhere: in the
proxy, in WebAssembly and in the Python version, which shares no code with it.

| File | What it holds | Who has to agree |
|---|---|---|
| `siege-0.1.0.jsonl` | 1,498 requests from people, crawlers and bots through the engine **of version 0.1.0**: who they were taken for, the verdict, the expected cost, the cookie | Rust, Python |
| `costs-0.1.0.jsonl` | 600 measurements of all sorts of addresses and 300 estimates by the cost model of version 0.1.0 | Rust, Python |
| `door.jsonl` | A crowd at `Door`, the engine with its line and its waiting page: every answer, header, cookie and wake-up | Rust, WebAssembly, Python |

Numbers have to match to the last bit.

The first two were made before the engine moved into this crate, with [`record/`](record). That
puts a recorder into the 0.1.0 source, taken from git, and changes two things in it: the clock
and the random numbers are set by the recorder, and pages are kept in order of name. 0.1.0 kept
them in a hash map, whose order is different in every run, and let it settle ties between pages
seen equally often. So it did not always agree with itself: `AS_IT_WAS=1 record/record.sh`
counts up to 17 of the 900 lines of the second file that change from one run to the next.
The engine now goes by name, which makes it the same in every run.

`door.jsonl` comes from the engine here. After a change that is meant to change decisions,
write it anew with `RECORD=1 cargo test -p wicketgate-core --test door`, and read the difference.
