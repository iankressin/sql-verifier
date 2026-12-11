# Frontier model SQL results update (as of 2026-12-11)

## Q1. Which of the latest frontier models appear on the official SQL leaderboards, with what scores?

### Takeaway
Late-2026 frontier models show up mainly on two BIRD-team boards: **BIRD Mini-Dev 2026** (re-annotated, multi-dialect, released 2026-10-28) and **LiveSQLBench Base**. Claude Opus 5.5 leads Mini-Dev 2026 as a raw model (87.13). Agent systems built on Opus 5.5 hold the top two spots (89.60 and 89.13) and #1 on LiveSQLBench (AntQL 1.1, 57.00). The main BIRD test boards (EX / single-model) and all three Spider 2.0 boards have **no** entries that name Opus 5.5, Fable, Sonnet/Haiku 5.5, GPT-6.x, or Gemini 4. BIRD-Interact and BIRD-CRITIC show no current-generation entries.

### Cited Findings

**BIRD Mini-Dev 2026, overall EX across SQLite/MySQL/PostgreSQL. bird-bench.github.io, page "Updated November 9, 2026"; fetched 2026-12-11** — [BIRD](https://bird-bench.github.io)
- #1 KORD bundle + inspect mode (KIT + KCL), agent on **Claude Opus 5.5**: 89.60 (Nov 30, 2026)
- #2 Execution-guided repair (Ashish Sinha), agent on **Claude Opus 5.5**: 89.13 (Nov 24, 2026)
- #3 **GPT-6.1 Sol** (OpenAI, raw model, run by the BIRD team): 87.27 (Oct 28, 2026)
- #4 **Claude Opus 5.5** (raw): 87.13 (Oct 28, 2026)
- #5 **Claude Sonnet 5.5** (raw): 84.20 (Oct 28, 2026)
- #6 Qwen3.8-Flash-Next: 68.33; #7 DeepSeek-V4.1-Flash: 59.67; #8 **Claude Haiku 5.5**: 57.80; #9 GPT-6 Luna: 52.27; #10 GLM-5.3: 49.40; #11 Qwen3.6-35B-A3B: 21.13 (all Oct 28, 2026)
- Unranked, SQLite only: OriginOne Lumen-P on GLM-5.4, 90.60 (Dec 02, 2026). Empirical upper bound: 96.80.
- Mini-Dev Legacy board: schemagate on Claude Opus 5.5 scored SQLite 81.00 / MySQL 72.40 / PG 72.60 (Oct 19, 2026). SDIP on **Gemini 3.8 Flash** scored PG 69.00 (Oct 18, 2026).
- The Mini-Dev 2026 update (annotation fixes, Harbor-format tasks) was released 2026-10-28 — [BIRD news](https://bird-bench.github.io)

**BIRD main boards (test EX, single-model track, dev, R-VES)** — [BIRD](https://bird-bench.github.io)
- Overall test #1: AskData (AT&T), 83.40 (Oct 22, 2026). Base LLM not disclosed. None of the top 15 discloses a frontier base LLM.
- Single-trained-model #1: Gemini-SQL2 (Google), 80.04 (Jun 2026), reportedly built on Gemini 3.1 Pro — [AI Weekly, secondary](https://aiweekly.co/alerts/googles-gemini-sql2-tops-bird-text-to-sql-at-8004)
- Most recent named OpenAI raw entry: GPT-5.5-xhigh, 72.55 test (Apr 28, 2026)
- No test or dev entries for Opus 5.5, Fable, GPT-6 Astra, or Gemini 4.

**LiveSQLBench Base (success rate). livesqlbench.ai; fetched 2026-12-11. The board header says "Last Updated: 2026-03-02", but rows are dated through Nov 2026** — [LiveSQLBench](https://livesqlbench.ai)
- #1 AntQL 1.1, agent on **Claude Opus 5.5**: 57.00 (2026-10-12)
- #2 AskRUI: 50.33 (2026-10-14), base not stated
- #5 Jitto Build, agent on **Claude Opus 5.5 (high)**: 41.33 (2026-09-26)
- #7 **Gemini 4 Hydrogen Agent**: 38.17 (2026-11-14)
- #9 **OpenCode-Grok4.7**, agent harness: 37.50 (2026-09-29)
- #10 Gemini 3.1 Pro: 36.50 (2026-04-26); #13/#14 GPT-5.5 low/xhigh: 33.50 / 33.33
- #17 Qwen3.8-27B Agent: 31.17 (2026-11-14); #21 GLM-5.1: 29.00; DeepSeek only as R1 (24.50) and V3 (19.83)
- No entries for Fable 5.x, Sonnet/Haiku 5.5, GPT-6 Astra, or GPT-6.x Sol.

**Spider 2.0 (Snow / Lite / DBT). spider2-sql.github.io; no per-entry dates; fetched 2026-12-11** — [Spider 2.0](https://spider2-sql.github.io)
- Latest named frontier bases: Snow #3 QUVI-3 + Gemini-3-pro-preview, 94.15; Snow #7 QUVI-3 + Claude-Opus-4.6, 86.28; Lite #1 Tianqiong Data Agent + **GLM 5.2**, 76.23; Lite #20 AI-DIVE + DeepSeek-V4-Flash, 42.4; DBT #5 USTC-KCIL + GPT-5.4, 39.71.
- No Opus 5.5, Fable, Sonnet 5.5, GPT-6.x, Gemini 4, or Grok entries. All entries are agent systems; there is no raw-model column.

**BIRD-Interact / BIRD-CRITIC**
- The BIRD-Interact page's leaderboard table was empty in the fetched content. It names no 5.x/6.x/Gemini 4 models, and its latest news is dated 2026-04-26 — [BIRD-Interact](https://bird-interact.github.io/)
- The BIRD-CRITIC leaderboard's newest entries date from 2025-04-20 (o1-preview 35.5 on Open). There are no current-generation models — [BIRD-CRITIC](https://bird-critic.github.io/)

### Inferences
- Opus 5.5 is a common base for top Mini-Dev and LiveSQLBench agent submissions. Agent harnesses add roughly 2.5 pts over the raw model on Mini-Dev 2026 (89.60 vs 87.13), and roughly 16 pts on LiveSQLBench between agent entries (57.00 vs 41.33).
- Raw GPT-6.1 Sol and Opus 5.5 are statistically indistinguishable on Mini-Dev 2026 (87.27 vs 87.13).

### Gaps
- BIRD-Interact per-model rows (success rate, turns, cost) could not be retrieved; the table may be rendered by JavaScript.
- LiveSQLBench-Large-v1 results were not found.

## Q2. Do vendor launch posts / system cards report SQL or data-analysis scores?

### Takeaway
Neither Anthropic's Opus 5.5 post nor OpenAI's GPT-6 Astra post reports BIRD, Spider, LiveSQLBench, or DABstep. OpenAI reports only an internal "Data Science Tasks" score. "GPT Astra" is real, but its exact name is **GPT-6 Astra** (model ID `gpt-6-astra`).

### Cited Findings
- **GPT-6 Astra** is OpenAI's most capable model, with model ID `gpt-6-astra` and a 1.05M-token context — [OpenAI docs](https://developers.openai.com/api/docs/models/gpt-6-astra.md); [OpenAI launch](https://openai.com/index/gpt-6-astra/). Related models: GPT-6.1 Sol, GPT-6.1 Terra, GPT-6 Luna, and GPT-5.6 Sol. A Nov 17, 2026 update note on the launch page references a newer **GPT-6.2 Astra and Sol** — [OpenAI](https://openai.com/index/gpt-6-astra/)
- The GPT-6 Astra launch post reports "Data Science Tasks (Internal)": GPT-6 Astra 40.9%, GPT-5.6 Sol 30.5%, Claude Fable 5 34.7%. It also lists "Internal Database Migration Tasks" (score not captured). There are no public SQL benchmarks. The launch-page update notes are dated Sep 22, Sep 29, and Nov 17, 2026 — [OpenAI](https://openai.com/index/gpt-6-astra/)
- The Claude Opus 5.5 launch post (Sep 22, 2026) has no SQL or data benchmark. Its table includes Terminal-Bench 4.0 at 66.4%, which is general CLI work and not SQL-specific. Hex is quoted qualitatively about a "DataBench" task, with no score — [Anthropic](https://www.anthropic.com/news/claude-opus-5-5)
- **Claude Fable 5.2** was released around Nov 9, 2026. Secondary sources list a 14-eval table (FrontierCode 2.0 49.1%, etc.); none mention SQL benchmarks — [computingforgeeks, secondary](https://computingforgeeks.com/claude-fable-5-2-released-features-benchmarks/); [benchlm, secondary](https://benchlm.ai/models/claude-fable-5.2)
- **Gemini 4 Argon** was announced Sep 30, 2026. Variants Carbon, Neon, and Argon are reported, with four Gemini 4 models released Sep–Nov. Coverage mentions no SQL benchmarks — [Axios](https://axios.com/2026/09/30/google-gemini-4); [The New Stack](https://thenewstack.io/google-gemini-4-argon/); [Geeky Gadgets, secondary](https://www.geeky-gadgets.com/google-gemini-4-ai-models/)

### Inferences
- Vendors no longer headline text-to-SQL benchmarks. SQL capability shows up only through internal data-science or DB-migration evals (OpenAI) or qualitative partner quotes (Anthropic).

### Gaps
- The Opus 5.5 and Fable 5.2 system card PDFs were not checked directly.
- The Fable 5.2 primary Anthropic post was not fetched.
- The Gemini 4 model card was not fetched.
- The GPT-6.2 Astra launch content was not examined.

## Q3. Independent / third-party evals covering SQL or data agents

### Takeaway
The main independent data-agent result is the BIRD team's **Data Intelligence Index (DII) v1.0 Muscle**, released 2026-11-09. Only the top two of its 12 scores are published: Opus 5.5 at 71.2 and GPT-6 Astra at 70.4. Pydantic's model board has a small "sql_data_analysis" task, on which GPT-6 Astra scores 100%. No DABstep, Artificial Analysis, or Vals.ai SQL figures for these models were found.

### Cited Findings
- DII v1.0 Muscle has 500 hard data tasks (200 public, 300 held out) drawn from 9 benchmarks and packaged as Harbor environments. "Claude Opus 5.5 (71.2) and GPT-6 Astra (70.4) lead the 12 models scored." Release date Nov 9, 2026 — [BIRD news](https://bird-bench.github.io); [DII page](https://livesqlbench.ai/data-intelligence-index/). The harness behind these scores (raw vs agent), the other 10 models, and per-category scores were not shown. The DII page's v0.3 component list includes Mini-Dev, LiveSQLBench, BIRD-Critic, BIRD-Interact, Effi-SQL, DARE-Bench, and others.
- Pydantic AI model list: GPT-6 Astra scores 100% on "sql_data_analysis" (rank 1/48, $0.50/task with tools) and 75.2% across six benchmarks. The page gives no date, and its task description reads like optimization or routing puzzles rather than a standard text-to-SQL benchmark — [Pydantic](https://pydantic.dev/models/list/gpt-6-astra/pydantic_ai/). Treat this as low-weight.
- Artificial Analysis Intelligence Index v5 (Oct 27, 2026) puts Opus 5.5 (max) first at 58, GPT-6 Astra at 57, and GPT-6.1 Sol at 55. This is a general index, not SQL — [Artificial Analysis](https://artificialanalysis.ai/articles/artificial-analysis-intelligence-index-v5). Secondary copies of the article quote conflicting numbers.

### Inferences
- DII v1.0 is the only cross-benchmark data-agent ranking that places Opus 5.5 and GPT-6 Astra side by side. They are effectively tied, 0.8 pts apart.

### Gaps
- DABstep leaderboard data was not retrievable; the HF space returned only API instructions.
- No arXiv papers from late 2026 that evaluate these models on SQL were found within the search budget.
- Vals.ai and LMArena have no SQL-specific results found.
- No Grok 5.x or DeepSeek V4 (non-Flash) frontier SQL results were found.
- No multi-turn turns or cost data was found for any current model; BIRD-Interact rows were unavailable.
