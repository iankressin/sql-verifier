# First-Attempt (Single-Shot / pass@1) Correctness of LLMs and Agents on Text-to-SQL Benchmarks

All leaderboards were checked on 2026-12-11 unless stated otherwise. "EX" means execution accuracy: whether the result set matches the gold query's result. Almost every leaderboard number is a single submitted answer scored once, so it is effectively pass@1 at the system level. Top systems, however, often sample many candidates and select one internally (self-consistency, "Many"-candidate tracks, agentic retries against the live DB). They are not "first attempt" in the raw-model sense. Raw-model "Baseline" rows are the closest proxy for a single-shot LLM.

## Q1. Latest EX on the major benchmarks: best systems vs raw frontier models

### Takeaway
Academic benchmarks are close to saturation:
- Spider 1.0 tops out at 91.2% and has been frozen since Feb 2024.
- On BIRD test, the best system reaches 83.40% and the best raw model 72.55%, against a 92.96% human baseline.

Realistic and enterprise benchmarks remain hard:
- On Spider 2.0-Lite, the top agent reaches about 76%. On Spider2-DBT it reaches about 66%, with GPT-5-based agents around 40%.
- On LiveSQLBench, the top agent reaches 57%.
- On BIRD-Interact, GPT-5 reaches 8.7–17%.
- On BEAVER v3, agentic frameworks with GPT-5.2 reach 10.8%.

The two exceptions are Spider2-Snow, where the top systems claim over 90% (suspicious, see Q4), and narrow single-schema enterprise tests.

### Cited Findings

**Spider 1.0 (frozen leaderboard)**
- Spider 1.0 test, execution with values:

  | System | Score | Date |
  |---|---|---|
  | MiniSeek | 91.2 | Nov 2, 2023 |
  | DAIL-SQL + GPT-4 + Self-Consistency | 86.6 | Aug 20, 2023 |
  | DAIL-SQL + GPT-4 | 86.2 | — |
  | DIN-SQL + GPT-4 | 85.3 | — |

  The leaderboard has accepted no submissions since a Feb 5, 2024 notice — [Spider 1.0 leaderboard](https://yale-lily.github.io/spider)
- The Spider 2.0 site cites GPT-4o at 86.6% on Spider 1.0 — [Spider 2.0 site](https://spider2-sql.github.io/)

**BIRD (bird-bench.github.io, checked 2026-12-11)**
- Human performance (data engineers plus DB students): **92.96% test EX** — [BIRD leaderboard](https://bird-bench.github.io/)
- Top systems (test / dev EX) — [BIRD leaderboard](https://bird-bench.github.io/)

  | System | Organization | Test EX | Dev EX | Date |
  |---|---|---|---|---|
  | AskData | AT&T CDO-DSAIR | **83.40** | 78.49 | Oct 22, 2026 |
  | GrainSQL | Purdue | 82.95 | 77.77 | Sep 26, 2026 |
  | DataGallery-Text2SQL | Huawei | 82.39 | 78.10 | Sep 7, 2026 |
  | SiriusAI-SQL | Tencent | 82.28 | 77.77 | Aug 22, 2026 |
  | Agentar-Scale-SQL | Ant Group | 81.67 | 74.90 | Sep 25, 2025 |
  | Sber Text2SQL | SberData | 81.33 | — | Jun 19, 2026 |

- Single-trained-model track (test EX) — [BIRD leaderboard](https://bird-bench.github.io/)
  - Gemini-SQL2 ("Many" candidates; Google, Jun 3, 2026): 80.04
  - SiriusAI-SQL-27B (Nov 13, 2026): 78.70
  - JPMorganChase ReToolSQL (Sep 29, 2026): 78.14
  - Amazon Prime SeQueL (Nov 5, 2026): 77.81
- Raw-model baselines (test EX / dev EX) — [BIRD leaderboard](https://bird-bench.github.io/)

  | Model | Test EX | Dev EX | Date |
  |---|---|---|---|
  | GPT-5.5-xhigh | **72.55** | — | Apr 28, 2026 |
  | Claude Opus 4.6 | 70.15 | 68.77 | Feb 21, 2026 |
  | Qwen3-Coder-480B-A35B | 68.14 | 66.17 | — |
  | Claude 4.5 Sonnet | 66.85 | 67.34 | — |
  | GLM-4.7 | 62.94 | — | — |
  | DeepSeek-R1 | 60.93 | — | — |
  | Kimi-K2-Thinking | 59.87 | — | — |
  | GPT-4 | 54.89 | — | Jul 2023 |
  | Claude-2 | 49.02 | — | Jul 2023 |

  The leaderboard lists no standalone raw Gemini baseline.
- Gaps between groups on BIRD test:
  - Best raw frontier model vs. best system: about 11 points (72.55 vs 83.40).
  - Best system vs. human: about 9.5 points (83.40 vs 92.96).
  - Best raw model vs. human: about 20 points — derived from [BIRD leaderboard](https://bird-bench.github.io/)

**Spider 2.0 (spider2-sql.github.io, checked 2026-12-11; the page gives no per-entry dates)**
- Original paper baselines:
  - o1-preview "solve only 17.1%" of Spider 2.0 tasks; GPT-4o about 10.1%.
  - Spider-Agent + o1-preview: 23.58 (Snow), 23.03 (Lite), 13.24 (DBT).
  - Spider-Agent + GPT-4o: 12.98 (Snow), 13.16 (Lite), 7.35 (DBT).
  - Source: [Spider 2.0 site](https://spider2-sql.github.io/)
- Spider2-Lite (BigQuery, Snowflake and SQLite; 547 tasks), top entries — [Spider 2.0 site](https://spider2-sql.github.io/)

  | System | Score |
  |---|---|
  | Tencent Tianqiong Data Agent + GLM 5.2 | **76.23** |
  | DecisionX Agent | 74.95 |
  | Kaelio ktx | 73.67 |
  | Snowflake/UCSD DivSkill-SQL | 73.13 |
  | Oracle SOMA-SQL | 72.02 |
  | JetBrains Databao | 69.65 |
  | DAQUV QUVI-2.3 + Claude-Opus-4.5 | 65.81 |

- Spider2-Snow (547 tasks), top entries — [Spider 2.0 site](https://spider2-sql.github.io/)

  | System | Score |
  |---|---|
  | Genloop Sentinel Agent v2 Pro | **96.70** |
  | usenative.ai Native mini | 96.53 |
  | QUVI-3 + Gemini-3-pro-preview | 94.15 |
  | Tencent TCDataAgent-SQL | 93.97 |
  | Paytm Prism Swarm + Claude-Sonnet-4.5 | 90.49 |
  | QUVI-3 + Claude-Opus-4.6 | 86.28 |
  | AT&T/RelationalAI Ask Data | 86.28 |
  | ByteDance ByteBrain-Agent | 84.10 |

- Spider2-DBT (68 tasks, dbt project editing), top entries — [Spider 2.0 site](https://spider2-sql.github.io/)
  - SignalPilot Agent: **65.6**
  - JetBrains Databao Agent: 60.29
  - Shadowfax-DBT-Agent + GPT-5: 41.18
  - Spider-Agent-Extended + GPT-5: 39.71
  - USTC-KCIL + GPT-5.4: 39.71
  - C3 AI DIA: 37.50
  - Spider-Agent-DBT + GPT-5.4: 35.29
  - Chicory + Claude Sonnet 4.5: 35.29
- A later paper reports a code-agent framework over a frontier reasoning model at 21.3% on Spider 2.0, against 91.2% on Spider 1.0. This figure comes from a search summary — [arXiv 2507.14372 (Text-to-SQL for Enterprise Data Analytics)](https://arxiv.org/pdf/2507.14372)

**LiveSQLBench (livesqlbench.ai, checked 2026-12-11; page says "Last Updated: 2026-03-02" but lists later submissions)**
- The metric is Success Rate on the Base-Lite (2025-05-28) and Base-Full v1 (2025-09-04) sets combined. There are 54 entries. Source: [LiveSQLBench](https://livesqlbench.ai/)

  | System | Success rate | Submitted |
  |---|---|---|
  | AntQL 1.1 (Claude Opus 5.5) | **57.00** | 2026-10-12 |
  | AskRUI | 50.33 | 2026-10-14 |
  | DIA | 48.00 | 2026-05-29 |
  | ShanHe 2.0 | 42.83 | — |
  | Jitto Build (Claude Opus 5.5 high) | 41.33 | — |
  | MiniMax M3 (Claude Code) | 40.17 | — |
  | Gemini 4 Hydrogen Agent | 38.17 | — |
  | Claude Opus 4.6 (OpenHands CLI) | 38.00 | 2026-03-27 |
  | OpenCode-Grok4.7 | 37.50 | — |
  | Gemini 3.1 Pro (raw) | **36.50** | 2026-04-26 |
  | Mixtral 8x7B (lowest entry) | 2.33 | — |

- LiveSQLBench-Large-v1 was released 2026-03-02 but showed no scores — [LiveSQLBench](https://livesqlbench.ai/)

**BIRD-Interact (ICLR 2026 Oral)**
- GPT-5 completes only **8.67%** of tasks in c-Interact (conversational) and **17.00%** in a-Interact (agentic). The full suite has 600 tasks; a Lite version has 300 — [ICLR 2026 listing](https://iclr.cc/virtual/2026/oral/10007487); [arXiv 2510.05318](https://arxiv.org/html/2510.05318v3)

**Archer (arithmetic, commonsense and hypothetical reasoning)**
- The original 2024 paper reports GPT-4 + DIN-SQL at **6.73% EX** on the Archer test set — [arXiv 2402.12554](https://arxiv.org/pdf/2402.12554)
- In the 2025 Archer NL2SQL Challenge, Oracle's planner plus SQL agent on GPT-5 ranked #1 with **54.96%** (English). It beat runner-up HIT-SCIR by 6.3 points. This is a vendor blog claim; a 2026 paper cites the same 54.96 — [Oracle blog](https://blogs.oracle.com/cloud-infrastructure/post/oracle-wins-archer-nl2sql-challenge); [Archer site](https://sig4kg.github.io/archer-bench/); [arXiv 2603.04241](https://arxiv.org/pdf/2603.04241)

**BEAVER (enterprise data warehouses)**
- **v2 (Jan 20, 2025):**
  - Data: 203 questions from two warehouses (DW and NW); 465 tables across 6 DBs; 77.5 tables per DB on average.
  - One-shot EX with top-10 table retrieval:

    | Model | Spider | BIRD | BEAVER |
    |---|---|---|---|
    | GPT-4o | 69.5 | 30.9 | **0.0** |
    | Llama3.1-70B | 60.3 | 25.8 | 0.0 |

  - With gold tables plus column mappings given, GPT-4o reached only **4.2%**.
  - Source: [BEAVER v2](https://arxiv.org/html/2409.02038v2)
- **v3 (May 13, 2026):**
  - Data: expanded to 9,128 question-SQL pairs from real query logs; 812 tables; 19 domains.
  - "SOTA agentic frameworks using the advanced model GPT-5.2 achieve only **10.8%** accuracy." With all subtask annotations as oracle hints, accuracy reaches **30.1%**.
  - Source: [BEAVER abs (v3)](https://arxiv.org/abs/2409.02038)

**Other 2025–2026 enterprise benchmarks**
- **BIRD-Ent / Spider-Ent** (Findings of EMNLP 2026):
  - Setup: about 4,150 columns per query and up to 1.5M tokens of enterprise documents.
  - Results: SOTA models reach **39.1% EX** on BIRD-Ent and **60.5%** on Spider-Ent.
  - A secondary write-up claims a drop of up to 52% vs standard BIRD.
  - Source: [ACL Anthology 2026.findings-emnlp.1971](https://aclanthology.org/2026.findings-emnlp.1971/)
- **EntSQL** (arXiv 2606.03363, v1 June 2, 2026; v3 July 14, 2026):
  - Data: 1,066 Chinese-English examples across 5 business domains, grounded in long enterprise documents.
  - The best system scores "only **15.9%**" in English. The abstract does not say whether this is EX.
  - Source: [EntSQL](https://arxiv.org/abs/2606.03363)
- **Semantic-layer paired benchmark** (arXiv 2604.25149, Apr 28, 2026):
  - Setup: Contoso retail data on ClickHouse; 100 questions; paired *single-shot* protocol.
  - Models: Claude Opus 4.7, Claude Sonnet 4.6, GPT-5.4.
  - Results: **45.5–50.5%** with schema only, rising to **67.7–68.7%** with a 4 KB semantic-layer document. That is +17 to +23 points, with no significant difference between models.
  - Source: [arXiv 2604.25149](https://arxiv.org/abs/2604.25149)

### Inferences
- The raw single-shot frontier ceiling on BIRD is about 70–73% (GPT-5.5-xhigh, Claude Opus 4.6). Engineered systems add about 10 points, mostly through schema linking, candidate generation and selection, and execution-guided repair. Those extras are not first-attempt behavior.
- On the harder benchmarks, raw or lightly scaffolded frontier models land at about 35–40% (LiveSQLBench, Spider2-DBT with GPT-5). Strong agents roughly double the LiveSQLBench figure but still fail on a large share of tasks.
- Raw frontier models score close to each other once the context is fixed (e.g., 2604.25149). Context and grounding matter more than which frontier model is used.

### Gaps
- I found no current raw single-shot (no agent) numbers for GPT-5.x, Claude 4.x/5.x, or Gemini 3.x on Spider2-Lite or Spider2-Snow. The leaderboard entries are agent systems, and the page shows no entry dates.
- The Spider 1.0 leaderboard has been frozen since 2024, so no frontier-2026 Spider 1.0 numbers are official.
- I did not retrieve the current Archer leaderboard directly.
- The BIRD-Interact paper's Claude and Gemini numbers were not retrieved.
- dbt Labs' 2026 semantic-layer benchmark figures (90→98% for Claude; 32.7%→64.5% for unmodeled text-to-SQL, 2023→2026) appeared only in secondary search summaries. They are unverified and not cited as fact.

## Q2. Human/expert baselines

### Takeaway
BIRD is the only major benchmark with a standard published human baseline: 92.96% test EX. None of the other leaderboards I checked list one.

### Cited Findings
- BIRD human performance (data engineers plus DB students): 92.96% test EX — [BIRD leaderboard](https://bird-bench.github.io/)
- After correcting annotation errors on a 100-example BIRD Dev subset, CHESS scored 81%. This hints that the measured "human gap" is partly label noise — [Jin et al., arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)

### Inferences
- With about 50% annotation error rates (Q4), the 92.96% human baseline may itself reflect agreement with flawed gold labels in places. A "system vs human" gap of about 9.5 points should not be read precisely.

### Gaps
- I found no published human baselines for Spider 2.0, BEAVER, LiveSQLBench, or Archer in the sources checked.

## Q3. How much accuracy drops from Spider 1.0 to Spider 2.0 / BEAVER, and why

### Takeaway
The same model drops from 86–91% on Spider 1.0 to 10–24% on the original Spider 2.0 baselines. It drops to 0% on BEAVER v2 and about 11% on BEAVER v3 (GPT-5.2 agents).

The drivers are:
- Schema scale (tens to hundreds of tables, thousands of columns).
- Many more joins per query.
- Dialects, and project-level work such as dbt.
- Implicit business knowledge and assumptions.
- Ambiguity and multi-turn interaction.

### Cited Findings
- GPT-4o scores 86.6% on Spider 1.0 but 10.1% on Spider 2.0; o1-preview scores 17.1% — [Spider 2.0 site](https://spider2-sql.github.io/)
- The same model drops in the same harness (BEAVER v2, one-shot EX). GPT-4o goes Spider 69.5 → BIRD 30.9 → BEAVER 0.0. Llama3.1-70B goes 60.3 → 25.8 → 0.0 — [BEAVER v2](https://arxiv.org/html/2409.02038v2)
- Structural complexity per dataset — [BEAVER v2](https://arxiv.org/html/2409.02038v2)

  | Dataset | Tables per DB | Joins per query |
  |---|---|---|
  | Spider dev | 4.05 | 0.506 |
  | BIRD dev | 6.82 | 0.918 |
  | BEAVER | 77.5 | **4.01** |

- BEAVER error analysis on 50 sampled failures. Categories overlap — [BEAVER v2](https://arxiv.org/html/2409.02038v2)
  - Table retrieval failures:
    - insufficient information: 89.1%
    - missed connecting tables: 6.5%
    - domain-specific terms: 4.4%
  - SQL generation failures:
    - incorrect column mapping: 59.1%
    - missed implicit assumptions: 50.0%
    - complex queries: 27.3%
    - incorrect instance mapping: 22.7%
- BEAVER v3 shows that resolving the subtasks is the bottleneck. Oracle subtask hints raise GPT-5.2 agent accuracy from 10.8% to 30.1% — [BEAVER abs](https://arxiv.org/abs/2409.02038)
- BIRD-Ent adds about 4,150 columns per query and up to 1.5M tokens of documents. EX falls to 39.1%, against over 80% on standard BIRD — [ACL Anthology](https://aclanthology.org/2026.findings-emnlp.1971/)
- Interaction and ambiguity: GPT-5 scores 8.67% / 17.00% on BIRD-Interact — [ICLR 2026](https://iclr.cc/virtual/2026/oral/10007487)
- Project-level, multi-file SQL work: even with GPT-5-class agents, Spider2-DBT tops out at 65.6, and most GPT-5 agents score about 35–41 — [Spider 2.0 site](https://spider2-sql.github.io/)
- Reasoning-heavy questions (arithmetic, commonsense, hypothetical): Archer started at 6.73% EX (GPT-4 + DIN-SQL) — [arXiv 2402.12554](https://arxiv.org/pdf/2402.12554)
- Providing business context (a semantic layer) lifts single-shot frontier accuracy by 17–23 points — [arXiv 2604.25149](https://arxiv.org/abs/2604.25149)

### Inferences
- Roughly, first-attempt SQL correctness for frontier models falls in three bands:
  - About 85–90% on small clean schemas (Spider 1.0).
  - About 70% on BIRD-style single-DB questions with evidence.
  - About 10–40% on enterprise-scale or interactive tasks, unless heavy, task-specific scaffolding or curated context is added.
- Most enterprise failures are grounding failures: picking the wrong table or column, or missing implicit business rules. SQL syntax is rarely the problem. A verifier that checks semantic properties would catch a different class of error than execution-based retries do.

### Gaps
- I found no single controlled study that evaluates one 2026 frontier model, single-shot, across Spider 1.0, BIRD, Spider 2.0 and BEAVER with the same harness. BEAVER v2's GPT-4o row is the closest.

## Q4. Benchmark label quality and its effect on reported accuracy

### Takeaway
Gold annotations are badly flawed. Jin et al. (CIDR 2026 / arXiv 2601.08778, v3 Jan 19, 2026) found errors in 52.8% of BIRD Mini-Dev examples and 62.8% of the Spider2-Snow examples with public gold SQL. Correcting labels reshuffles BIRD rankings by up to ±9 places and changes EX by −7% to +31% relative. Leaderboard EX is therefore a noisy proxy for true correctness. Very high Spider2-Snow scores (over 90%) should be read with this in mind.

### Cited Findings
- Error rates (v3, revised Jan 19, 2026; leaderboard data cutoff Oct 20, 2025) — [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)
  - BIRD Mini-Dev: **52.8%** (263/498). This is up from the 32.3% previously reported by Arcwise.
  - Spider 2.0-Snow: **62.8%** (76/121 checked, i.e., only the examples with public gold SQL).
  - The CIDR 2026 version reports 66.1% for Spider2-Snow — [CIDR 2026](https://vldb.org/cidrdb/2026/text-to-sql-benchmarks-are-broken-an-in-depth-analysis-of-annotation-errors.html)
- Error categories as a share of erroneous examples, BIRD Mini-Dev / Spider2-Snow — [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)
  - E1, question–SQL logic mismatch: 29.3% / 48.7%
  - E2, schema or data misunderstanding: 57.8% / 57.9%
  - E3, domain knowledge: 10.7% / 11.8%
  - E4, ambiguous question or output format: 29.7% / 23.7%
- Leaderboard impact (16 open agents; 100-example BIRD Dev subset; 48 labels corrected) — [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)
  - Relative EX change ranged from −7% to +31%. 12 agents improved and 4 declined.
  - CHESS went from 62% to 81% EX and from rank 7 to rank 1.
  - Contextual-SQL fell from rank 1 to 7; OpenSearch-SQL from 2 to 11.
  - Spearman rank correlation between the original and corrected rankings was only 0.32 (p = 0.23).
- The SAR-Agent error detector reached 83% precision on BIRD Mini-Dev and 89% on Spider2-Snow — [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)
- The authors also cite an earlier estimate of errors in 49% of BIRD's financial-domain examples — [arXiv 2601.08778](https://arxiv.org/abs/2601.08778)
- Dataset versions change. BEAVER grew from 93 questions (v1) to 203 (v2) to 9,128 (v3). Cross-paper comparisons need the version stated — [BEAVER v2](https://arxiv.org/html/2409.02038v2); [BEAVER abs v3](https://arxiv.org/abs/2409.02038)

### Inferences
- With about half of BIRD and Spider2-Snow labels wrong, reported EX is capped and distorted in both directions. Correct answers are marked wrong, and gold-matching wrong answers are marked right. Systems tuned to the benchmark may be learning annotator quirks.
- Spider2-Snow top scores of 94–97% exceed what a benchmark with a 62.8% error rate in its public-gold subset should allow. Possible explanations are corrected or hidden gold sets, overfitting, or leakage. I found no source that resolves this, so treat those numbers with caution.
- For a static verifier, this argues against using execution-match on public benchmarks as ground truth for "correct SQL". Semantic or property-based checks are a complementary signal.

### Gaps
- No corrected full-benchmark EX figures were published. Only the 100-example BIRD subset was re-scored.
- I found no comparable audits of Spider2-Lite, LiveSQLBench, BEAVER or Archer labels.
- The Spider2 site does not explain how its top Snow entries were validated.
