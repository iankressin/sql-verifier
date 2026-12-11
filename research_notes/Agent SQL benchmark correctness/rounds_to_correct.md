# Rounds/Turns/Iterations LLM Agents Need to Reach a Correct SQL Query

Research date: 2026-12-11. All figures below come from primary papers or official benchmark pages unless flagged. Accessed via arXiv HTML and web search on 2026-12-11.

## Q1. Multi-turn / interactive benchmarks: success vs. turns, and turns per solved task

### Takeaway
Interactive SQL benchmarks show large gains from the first few rounds of execution feedback, then a plateau. On InterCode-SQL, gpt-3.5 jumps from 10.5% to 47.3% with up to 10 retries, but most of the error reduction happens at turn 2. On harder, ambiguity-heavy benchmarks such as BIRD-Interact, BIRD-CRITIC and Spider 2.0, frontier models still solve under about 30-40% of tasks, and an extra debugging phase adds only about 0.3-11 points.

### Cited Findings
**InterCode-SQL (Yang et al., NeurIPS 2023 D&B; arXiv 2306.14898, v3)**
- Single Turn vs. Try Again (up to n=10 turns), success rate on all difficulties: gpt-4 9.1% to 73.7%; gpt-3.5-turbo 10.5% to 47.3%; text-davinci-003 7.4% to 15.6%; text-bison-001 11.5% to 12.9%; chat-bison-001 7.9% to 9.9%; Vicuna-13B 2.6% to 6.3%; StarChat-16B 8.9% to 9.7% — [InterCode HTML v3](https://arxiv.org/html/2306.14898v3)
- gpt-3.5-turbo average turns: Try Again (n=10) 47.3% success in 7.25 avg turns; ReAct (n=10) 58.7% in 5.30 turns; Plan & Solve 49.1% in 4.29 turns — [InterCode HTML v3](https://arxiv.org/html/2306.14898v3)
- Per-turn error % for gpt-3.5 Try Again: 90.2% at turn 1, 46.4% at turn 2, 46.6% at turn 10, so it is flat after turn 2. 60.3% of second-turn actions are schema exploration (SHOW TABLES / DESC). The authors describe success as plateauing, with late turns repeating earlier actions or ignoring recent observations. Hard and extra-hard queries benefit least — [InterCode HTML v3](https://arxiv.org/html/2306.14898v3)

**BIRD-Interact (Huo et al., arXiv 2510.05318, v3; ICLR 2026 oral)**
- Headline: GPT-5 completes only 8.67% of full-suite tasks in c-Interact (conversational) and 17.00% in a-Interact (agentic) — [arXiv abstract](https://arxiv.org/abs/2510.05318), [ICLR 2026](https://www.iclr.cc/virtual/2026/oral/10007487)
- The task is in two phases: a priority sub-task, then a follow-up sub-task. Success rate is cumulative, and the follow-up rate is the end-to-end rate. In c-Interact Full (Table 2) the values are after a debugging turn, and the gain from debugging is in parentheses:
  - Gemini-2.5-Pro: priority 25.00 (+6.17), follow-up 16.33 (+2.50), $0.04/task
  - O3-Mini: 24.00 (+5.50), 15.83 (+1.83), $0.07/task
  - Claude-Sonnet-4: 22.33 (+6.67), 14.17 (+2.00), $0.29/task
  - Qwen-3-Coder-480B: 22.00 (+3.50), 10.83 (+2.00), $0.11/task
  - DeepSeek-Chat-V3.1: 18.50 (+1.50), 8.50 (+0.50), $0.12/task
  - Claude-Sonnet-3.7: 18.00 (+5.50), 8.33 (+1.33), $0.29/task
  - GPT-5: 14.50 (+0.67), 8.67 (+0.33), $0.08/task
  - Source: [BIRD-Interact HTML v3, Table 2](https://arxiv.org/html/2510.05318v3)
- a-Interact Full, priority then follow-up success rate: GPT-5 29.17 / 17.00 ($0.24/task); Claude-Sonnet-4 27.83 / 12.67 ($0.51); Claude-3.7 21.00 / 9.17 ($0.60); Gemini-2.5-Pro 20.33 / 10.33 ($0.22); O3-Mini 19.83 / 8.50 ($0.06); DeepSeek-V3.1 17.17 / 4.83 ($0.06); Qwen-3-Coder 13.33 / 4.17 ($0.07). The user simulator costs about $0.03/task — [BIRD-Interact HTML v3](https://arxiv.org/html/2510.05318v3)
- Success roughly halves from phase 1 to phase 2. For example, GPT-5 a-Interact drops from 29.17 to 17.00 and Gemini c-Interact from 25.00 to 16.33 — [same, Table 2](https://arxiv.org/html/2510.05318v3)
- Note on the headline numbers: the 14.50% (c) and 29.17% (a) figures for GPT-5 that some secondary reviews quote are the priority-phase (phase-1) rates. The 8.67% and 17.00% headline figures are the follow-up (end-to-end) rates — [Table 2](https://arxiv.org/html/2510.05318v3), [Liner review](https://liner.com/review/birdinteract-reimagining-texttosql-evaluation-for-large-language-models-via-lens)
- Task statistics (Table 1): about 13.04 (Lite) and 13.64 (Full) interactions per task; 5.16 (Lite) and 3.89 (Full) ambiguities per task; 2 sub-tasks per task — [BIRD-Interact HTML v3](https://arxiv.org/html/2510.05318v3)
- Budgets: c-Interact clarification turns are τ = m_amb + λ_pat. The a-Interact budget is B = 6 + 2·m_amb + 2·λ_pat, with default patience λ_pat = 3. "submit" and "ask" make up 60.87% of a-Interact actions — [BIRD-Interact HTML v3](https://arxiv.org/html/2510.05318v3)
- Interaction Test-Time Scaling (Fig. 4, Lite): success rises as the allowed turns increase, and Claude-3.7-Sonnet scales clearly. No numeric values are given in the text. "Memory grafting" (giving GPT-5 another model's clarification history) improves GPT-5's success rate significantly, which suggests GPT-5's weakness is communication rather than SQL — [BIRD-Interact HTML v3](https://arxiv.org/html/2510.05318v3)

**BIRD-CRITIC / SWE-SQL (arXiv 2506.18951; NeurIPS 2025)**
- The benchmark has 530 PostgreSQL tasks and 570 multi-dialect tasks (PG, MySQL, SQL Server, Oracle) for debugging user SQL issues. BIRD-Fixer (Qwen-2.5-Coder-14B, trained in SIX-GYM) scores 38.11% (PG) and 29.65% (Multi). The strongest baseline, O3-Mini, scores 38.87% (PG) and 33.33% (Multi). f-Plan Boosting yields 73.7% more successful teacher trajectories — [SWE-SQL HTML v2](https://arxiv.org/html/2506.18951v2), [abs v4](https://arxiv.org/abs/2506.18951v4), [NeurIPS poster](https://neurips.cc/virtual/2025/poster/115139)

**Spider 2.0 / Spider-Agent (arXiv 2411.07763; ICLR 2025)**
- o1-preview with Spider-Agent solves 21.36% of full Spider 2.0 — [Spider 2.0 paper](https://www.arxiv.org/pdf/2411.07763)
- Spider-Agent baselines on Snow/Lite: o1-preview 23.58 / 23.03; GPT-4o 12.98 / 13.16 — [ReFoRCE HTML v3](https://arxiv.org/html/2502.00675v3)
- The Spider2 leaderboard lists Spider-Agent + Claude-4-Sonnet at 25.78 (setting not confirmed) — [spider2-sql.github.io](https://spider2-sql.github.io/)
- A secondary summary claims Spider-Agent takes about 9 steps per task on average. Unverified; the paper's max-steps value was not retrieved — [emergentmind summary](https://www.emergentmind.com/topics/spider-2-0)

**LiveSQLBench**
- The first agent results (6 models via OpenHands, Base-Lite and Base-Full v1) were posted 2026-03-27. The metric is the fraction of tasks passing test cases — [livesqlbench.ai mirror](https://kelaenderkoe.pages.dev/float-https-livesqlbench.ai)
- A third-party snapshot dated 2026-05-06 gives a top aggregated success rate of 43.1%, with GPT-5.5 (x-high) at 37.36% and GLM 5.1 at 35.29% — [benchmarklist.com](https://benchmarklist.com/benchmarks/livesqlbench/)
- llm-stats (June 2026) shows a single self-reported MiniMax M3 score of 0.402 — [llm-stats](https://llm-stats.com/benchmarks/livesqlbench). These aggregations are not directly comparable.

### Inferences
- For simple, unambiguous tasks such as InterCode-SQL on Spider-dev, most of the value comes from turns 1-3. Turn 2 is mostly schema exploration, and later turns add little. A ReAct-style policy solves more tasks in fewer turns (about 5.3) than blind retry (about 7.3).
- In BIRD-Interact, a single post-hoc debugging turn adds only +0.3 to +2.5 points end-to-end and +0.7 to +6.7 on phase 1. The bottleneck is resolving ambiguity, not repairing syntax.
- Multi-phase tasks compound failure: success on the second sub-task is roughly 50-70% of phase-1 success.

### Gaps
- BIRD-Interact reports no per-model average turns or tool calls per solved task, and Fig. 4's numeric success-vs-turn values are not in the text.
- The Spider-Agent max-steps setting and verified average steps were not found.
- No SQL-specific tau-bench or MINT numbers were found within the search budget.
- InterCode's per-turn success curve (Fig. 3) is only available as a plot.
- The current LiveSQLBench agent leaderboard could not be loaded directly.

## Q2. Self-correction / refinement rounds: accuracy after 0, 1, 2, ... rounds; plateau

### Takeaway
Explicit fix/refine loops typically add about 1-4 points of execution accuracy (EX) on BIRD/Spider. Systems cap them at about 3 attempts because gains vanish after the first one or two rounds. RL-trained multi-turn agents gain mostly from training with more turns; at inference, going from 5 to 10 turns adds about 0 to 0.6 points.

### Cited Findings
- **Self-Debugging (Chen et al., ICLR 2024, arXiv 2304.05128):** On Spider, where there are no unit tests, self-debugging with code explanation consistently improves the baseline by 2-3%, and by 9% on the hardest-level problems. With unit tests (TransCoder, MBPP) the gain is up to 12%. Self-debugging can match baselines that sample more than 10x more candidates — [arXiv 2304.05128](https://arxiv.org/abs/2304.05128v2), [ICLR 2024 PDF](https://proceedings.iclr.cc/paper_files/paper/2024/file/2460396f2d0d421885997dd1612ac56b-Paper-Conference.pdf). A secondary source gives Codex Spider 81.3 to 84.1; not verified against Table 2.
- **CHASE-SQL (Google, ICLR 2025, arXiv 2410.01943):** The query fixer allows at most β = 3 fix attempts. Its effect on single-candidate BIRD-dev EX with Gemini 1.5 Pro: baseline 57.75 to 61.58 (+3.83); QP-CoT 63.62 to 65.51 (+1.89); DC-CoT 63.92 to 65.77 (+1.85); OS-CoT 67.09 to 68.02 (+0.93). Removing the fixer from the full system costs 3.78 points (73.01 to 69.23). Stronger generators gain less from fixing — [CHASE-SQL HTML](https://arxiv.org/html/2410.01943v1)
- **ReFoRCE (Snowflake/UCSD, arXiv 2502.00675):** Caps self-correction at 3 attempts per query (Alg. 1). Column exploration stops after 3 consecutive errors (Alg. 2). It runs 3 parallel threads with a model vote. No ablation by iteration count is reported — [ReFoRCE HTML v3](https://arxiv.org/html/2502.00675v3). Scores: v5 reports 35.83 (Spider 2.0-Snow) and 36.56 (Lite); earlier versions reported 31.26 / 30.35 — [arXiv v5](https://arxiv.org/pdf/2502.00675v5), [abs](https://arxiv.org/abs/2502.00675)
- **MAC-SQL (arXiv 2312.11242):** The Refiner loops on execution errors. BIRD EX is 59.39 (dev) and 59.59 (test). No per-iteration curve was found — [MAC-SQL](https://arxiv.org/html/2312.11242v2). MAG-SQL (per-sub-SQL refinement) scores 61.08 vs. MAC-SQL 57.56 with GPT-4 in its own setup — [MAG-SQL](https://arxiv.org/html/2408.07930v4)
- **MARS-SQL (arXiv 2511.01008; ICML 2026), BIRD-dev EX by training max turns and inference turn limit, greedy (Table 10):**
  - Base model: 54.43 (T=1), 55.41 (T=5), 55.76 (T=10)
  - Trained with T=1: 66.41 / 66.95 / 67.60
  - Trained with T=5: 67.60 / 69.30 / 68.25
  - Trained with T=10: 67.73 / 69.36 / 69.88
  - After selection over 8 candidates: trained-T=5 at inference T=5 gives 77.84 (final). Trained-T=10 gives 76.86 / 77.12 / 77.57 at T=1/5/10
  - Source: [MARS-SQL HTML](https://arxiv.org/html/2511.01008v1)
- **SkyRL-SQL-7B (NovaSky, Berkeley; NeurIPS 2025 workshop):** Trained with multi-turn RL on only 653 samples and evaluated with 5 turns on Spider variants. It improves base EX by up to 9.2% across 5 Spider benchmarks and beats GPT-4o and o4-mini. Against single-turn training on the same data, multi-turn training reaches a 60% reward 2.8x faster in training steps (secondary summary) — [NeurIPS 2025](https://neurips.cc/virtual/2025/128018), [HF dataset](https://huggingface.co/datasets/NovaSky-AI/SkyRL-SQL-653-data-newfmt), [Substack summary](https://machinelearningatscale.substack.com/p/text-to-sql-just-got-a-lot-better)
- **Arctic-Text2SQL-R1 (Snowflake, arXiv 2505.20315):** Inference-time value retrieval plus majority voting add only small gains on BIRD-dev: 14B goes from 70.1 to 70.8, 32B from 70.5 to 71.5 — [Arctic-Text2SQL-R1](https://arxiv.org/html/2505.20315v2)
- Other reference points: Alpha-SQL (MCTS, zero-shot) 32B scores about 69.7% BIRD-dev with self-consistency — [Alpha-SQL](https://arxiv.org/pdf/2502.17248); SQL-R1-7B 66.60 BIRD-dev (as cited in [Arctic-Text2SQL-R1](https://arxiv.org/html/2505.20315v2))

### Inferences
- There is a consistent design convergence on at most 3 repair attempts (CHASE-SQL β = 3, ReFoRCE 3 attempts / 3 consecutive errors). That matches the InterCode finding that error rates flatten after turn 2.
- The marginal value of a fix round shrinks as the base generator improves: +3.8 for a weak baseline vs. +0.9 for the best CHASE generator.
- In MARS-SQL, training with more turns (T = 1 to 5) is worth about +2.4 greedy EX. Raising the inference turn limit is worth far less (at most about 1.5 points, sometimes negative).

### Gaps
- DIN-SQL, CHESS, XiYan-SQL and MAGIC per-round ablations were not retrieved within budget.
- No source gave an explicit accuracy-at-round-0/1/2/3 table for a fixer; the curves are inferred from caps and ablations.
- The SkyRL-SQL blog's per-benchmark table was not readable (Notion page did not render).

## Q3. pass@k vs pass@1 and oracle-vs-actual selection gap

### Takeaway
Sampling more candidates raises the oracle upper bound steeply up to k ≈ 8-16 (about +15-18 points over greedy on BIRD), then saturates. Real selectors recover only about half to two-thirds of that headroom, leaving a 6-16 point oracle gap.

### Cited Findings
- **MARS-SQL pass@k on BIRD-dev (Table 11):** k=1 69.30; k=2 74.04; k=4 79.71; k=8 83.76; k=16 86.31; k=32 87.54. Marginal gain per doubling: +4.7, +5.7, +4.1, +2.6, +1.2 — [MARS-SQL HTML](https://arxiv.org/html/2511.01008v1)
- **MARS-SQL selection vs. pass@8 = 83.76 (Table 14):** generative validation agent 77.84 (gap 5.92); LLM judge GPT-4.1 75.15; self-consistency 72.93; LLM judge Qwen-7B 70.47 — [MARS-SQL HTML](https://arxiv.org/html/2511.01008v1)
- **CHASE-SQL, BIRD-dev with Gemini 1.5 Pro:** single query 63.01; self-consistency 68.84; full selector 73.01; oracle upper bound 82.79 over 21 candidates (3 generators x 7). The authors say growing the pool beyond about 20 gave no significant improvement. The pairwise selection agent beats self-consistency by about 6 points per generator — [CHASE-SQL HTML](https://arxiv.org/html/2410.01943v1), [ICLR 2025 PDF](https://proceedings.iclr.cc/paper_files/paper/2025/file/974ff7b5bf08dbf9400b5d599a39c77f-Paper-Conference.pdf)
- **Spider2-Lite with GPT-5.4 (2026):** CHASE-SQL pass@8 76.42 vs. selected 60.69 (oracle gap 15.72). DIVSKILL-SQL narrows the gap to 13.89 — [Residual Skill Optimization, arXiv 2605.21792](https://arxiv.org/pdf/2605.21792)
- A 2026 paper reports a "generation-selection gap" on BIRD of pass@K 58.8% vs. pass@1 of about 50% — [arXiv 2604.15163](https://arxiv.org/pdf/2604.15163)
- Self-Debugging matches baselines that sample more than 10x more candidates, so one feedback-guided round is roughly worth an order of magnitude more samples — [arXiv 2304.05128](https://arxiv.org/abs/2304.05128v2)

### Inferences
- Rough rule of thumb: each doubling of k adds about 4-6 points to the oracle up to k = 8, then about 1-3. Beyond about 16-20 candidates the oracle saturates, consistent with CHASE-SQL's "beyond 20" finding.
- The oracle gap grows on harder benchmarks: about 6-10 points on BIRD vs. about 14-16 on Spider2-Lite. Selection, not generation, is the binding constraint there.

### Gaps
- No pass@k curves were retrieved for Arctic-Text2SQL-R1, SQL-R1, XiYan-SQL or Alpha-SQL.
- CHASE-SQL's upper bound by candidate count exists only as a figure.

## Q4. Token / cost / latency per query

### Takeaway
Reported per-task costs for interactive SQL agents are cents to about $0.60. Cost per solved task is much higher because success rates are low. Most text-to-SQL papers do not report tokens or latency.

### Cited Findings
- BIRD-Interact cost per task (Full):
  - c-Interact: Gemini-2.5-Pro $0.04, O3-Mini $0.07, GPT-5 $0.08, Qwen-3-Coder $0.11, DeepSeek-V3.1 $0.12, Claude-Sonnet-3.7/4 $0.29
  - a-Interact: DeepSeek/O3-Mini $0.06, Qwen $0.07, Gemini $0.22, GPT-5 $0.24, Claude-4 $0.51, Claude-3.7 $0.60
  - User simulator: about $0.03/task
  - Source: [BIRD-Interact HTML v3](https://arxiv.org/html/2510.05318v3)
- BIRD-Interact task statistics: about 33 tokens per user query and 252 tokens per gold SQL (Full) — [BIRD-Interact HTML v3](https://arxiv.org/html/2510.05318v3)
- CHASE-SQL does not report cost or latency. It uses Gemini 1.5 Flash as the selection model for its lower latency — [CHASE-SQL HTML](https://arxiv.org/html/2410.01943v1)
- ReFoRCE does not report cost, latency or tokens — [ReFoRCE HTML v3](https://arxiv.org/html/2502.00675v3)

### Inferences
- Derived cost per solved end-to-end task in a-Interact: GPT-5 $0.24 / 0.17 ≈ $1.41; Claude-Sonnet-4 $0.51 / 0.1267 ≈ $4.03. In c-Interact, Gemini-2.5-Pro costs $0.04 / 0.1633 ≈ $0.25. These are derived estimates, not reported figures.
- A CHASE-style pipeline with 21 candidates, up to 3 fixes each, and pairwise selection implies dozens of LLM calls per query. The exact count was not reported.

### Gaps
- No verified per-query token, latency or LLM-call counts were found for CHESS, CHASE-SQL, ReFoRCE, XiYan-SQL or Spider-Agent within the search budget.
- Vendor blog cost figures (Databricks, Google, Alibaba) were not retrieved.
