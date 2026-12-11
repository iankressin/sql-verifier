# SQL tasks LLMs/agents never get right: residual failure rates and error taxonomies

Research date: 2026-12-11. All figures are tied to the cited source and date. Where a figure came only from a search-engine summary or a secondary source and was not confirmed in the primary text, it is marked **[secondary/unverified]**.

## Q1. How many tasks stay unsolved by any model or system (Spider 2.0, BIRD, BIRD-Interact, BIRD-CRITIC, BEAVER, LiveSQLBench; pass@k ceilings, oracle upper bounds)?

### Takeaway
Single-attempt scores on the hard, agentic benchmarks are still low: BIRD-Interact is about 17–29% for the best model, BEAVER about 11%, BIRD-CRITIC and LiveSQLBench about 35–46%. On BIRD dev, the oracle@k ceiling (at least one of k candidates is correct) levels off around 77–78%, so roughly 22% of BIRD dev questions are never answered correctly even when a strong system samples 16 candidates. A large share of these "never solved" items are benchmark defects rather than model failures: audits find wrong gold labels in 50–66% of examples, and about 23% of universally failed Spider 2.0-AIFunc items have annotation problems.

### Cited Findings
**Spider 2.0**
- At release, o1-preview with the authors' code-agent framework solved only 21.3% of the 632 Spider 2.0 tasks. The same setup scored 91.2% on Spider 1.0 and 73.0% on BIRD (v1 posted 2024-11-12, v2 posted 2025-03-17, ICLR 2025 Oral). — [Spider 2.0, arXiv 2411.07763](https://arxiv.org/abs/2411.07763)
- Current top scores on the official leaderboard (fetched 2026-12-11; the page gives no per-entry dates):
  - Spider 2.0-Snow: 96.70 (Genloop Sentinel Agent v2 Pro)
  - Spider 2.0-Lite: 76.23 (Tencent Tianqiong Data Agent + GLM 5.2)
  - Spider 2.0-DBT: 65.6 (SignalPilot Agent)
  - Source: [Spider 2.0 leaderboard](https://spider2-sql.github.io/)
  - The Snow gold queries were updated on 2025-10-29 ([Jin et al., arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)), so the near-saturated Snow score should be read against a changing gold set.
- Spider 2.0-AIFunc (465 instances, preprint arXiv 2607.06229, July 2026): the best proprietary models reach 67–70% execution accuracy (GPT-5.4-class model 70.3%, Claude Sonnet 4.6 69.0%). The best open-source model reaches 58.1%. — [Spider 2.0-AIFunc, arXiv 2607.06229](https://arxiv.org/pdf/2607.06229)
- In that paper's stratified error analysis, stratum S1 contains instances where all three strong proprietary models (Claude Opus 4.6, Gemini 3.1 Pro, GPT-5.4) fail. In a sample of 30 S1 instances:
  - 7 (23%) show annotation issues: the gold query encodes constraints that are not in the instruction, or the question admits multiple valid answers.
  - The authors say "a non-trivial portion of universal failures may reflect benchmark limitations rather than model deficiencies."
  - Source: [arXiv 2607.06229](https://arxiv.org/pdf/2607.06229)

**BIRD (oracle and pass@k ceilings)**
- SIRIUS-SQL (preprint, June 2026) reports oracle ceilings on BIRD dev (all 1,534 questions), with Oracle@k = at least one of k sampled SQLs returns the correct result:
  - Qwen3-Coder pools: 78.16 Oracle@k, against 71.45 final EX.
  - Qwen3-235B pools: about 77.3–77.4 Oracle@k, against about 71.6–71.8 final EX.
  - Going from k=8 to k=16 adds only 27–28 reachable questions per generator, because "new samples largely repeat what the pool already contains."
  - In two single-generator pools, 122 and 100 questions had a correct SQL in the pool but majority voting still picked a wrong one (the voting–oracle gap).
  - Source: [SIRIUS-SQL, arXiv 2606.01246](https://arxiv.org/pdf/2606.01246)
- DPC (preprint, April 2026) reports Pass@5 of about 57–59% on BIRD versus Pass@1 of about 50% (the "generation–selection gap"). These numbers are model-dependent. — [DPC, arXiv 2604.15163](https://arxiv.org/pdf/2604.15163) **[secondary/unverified: figures from search summary]**
- A small feasibility study (8 candidates from a 7B model on BIRD Mini-Dev) reports 57.4% oracle pass@K against 46.6% self-consistency accuracy. — [j0ker70/text2sql-verification-routing (GitHub)](https://github.com/j0ker70/text2sql-verification-routing) **[secondary, non-peer-reviewed]**

**BIRD-Interact** (arXiv 2510.05318; v3 dated 2026-03-24; ICLR 2026 Oral)
- Full set, best results:
  - c-Interact (protocol-guided): Gemini-2.5-Pro, 25.00% priority success rate (SR) and 16.33% follow-up SR.
  - a-Interact (agentic): GPT-5, 29.17% priority SR and 17.00% follow-up SR.
- GPT-5 has the lowest c-Interact score (14.50% priority SR) despite strong SQL generation. The authors attribute this to communication and ambiguity-resolution quality.
- Tasks contain on average 3.89 ambiguities each (Full) and 5.16 (Lite).
- Source: [BIRD-Interact, arXiv 2510.05318v3](https://arxiv.org/html/2510.05318v3)

**BIRD-CRITIC, LiveSQLBench, BEAVER**
- BIRD-CRITIC: reported top scores conflict.
  - One arXiv table lists Claude Opus 4.6 at 46.2 (SQLite debugging).
  - Other briefs say 35.5% or 44–45%.
  - Source: search results pointing to [BIRD-RL, arXiv 2610.29426](https://arxiv.org/pdf/2610.29426) and [SWE-SQL, arXiv 2506.18951](https://arxiv.org/pdf/2506.18951) **[secondary/unverified]**
- LiveSQLBench: a research brief says no model clears about 44%. An arXiv table lists OpenHands + Kimi 2.5 at 32.2 on the PostgreSQL generation track. — [search summary; GitHub research brief](https://github.com/chamaya00/background-research-agents/issues/40) **[secondary/unverified]**
- BEAVER (enterprise warehouses): a 2026 blog says the best agent framework scored 10.8% with GPT-5.2, and no model exceeded 11.4% in the May 2026 revision. — [BEAVER paper (arXiv 2409.02038v3)](https://arxiv.org/html/2409.02038v3) for context **[2026 numbers secondary/unverified]**

**Gold-label errors inflate the "unsolvable" fraction**
- Jin et al. (UIUC) audits, by version:
  - arXiv v3 (2026-01-19): 52.8% of BIRD Mini-Dev examples (263/498) and 62.8% of Spider 2.0-Snow examples (76/121 with public gold) contain annotation errors.
  - CIDR 2026 / VLDB version: 66.1% for Spider 2.0-Snow.
  - Sources: [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3); [CIDR 2026 version](https://vldb.org/cidrdb/2026/text-to-sql-benchmarks-are-broken-an-in-depth-analysis-of-annotation-errors.html)
- Earlier estimates cited by Jin et al.: 32.3% of BIRD Mini-Dev (Arcwise, 2024) and 49% of BIRD financial-domain examples (Wretblad et al., 2024). — [arXiv 2601.08778](https://arxiv.org/abs/2601.08778). I could not locate the original Arcwise post.
- NL2SQL-BUGs used GPT-4o plus manual validation and found semantically wrong gold SQL in 16 Spider dev queries (1.55%) and 106 BIRD dev queries (6.91%). This is a much narrower definition than Jin et al.'s. — [NL2SQL-BUGs, arXiv 2503.11984 (KDD 2025)](https://arxiv.org/abs/2503.11984)
- The BIRD maintainers re-cleaned the dev set; GPT-4 EX rose from 46.35 to 49.15 after cleaning. Mini-Dev was released in June 2024 and significantly updated in July 2025. — [bird-bench.github.io](https://bird-bench.github.io)

### Inferences
- On BIRD dev, about 22% of questions are unreachable by strong 2026 pools at k=16 (100 − ~78 Oracle@k). Given the measured gold-error rates, a large part of that 22% is probably mislabeled or ambiguous rather than truly beyond models. The true "model can't do it" residual is likely in the single digits to low teens, but no study measures this directly.
- Oracle@k levels off quickly (+27–28 questions going from k=8 to 16). Sampling more does not reach the residual; it needs different information (schema or domain knowledge, or clarification).
- On interactive and enterprise benchmarks (BIRD-Interact, BEAVER), 70–90% of tasks remain unsolved in a single run. The dominant cause is underspecification or ambiguity and missing enterprise context, not SQL syntax.

### Gaps
- I found no published "unsolved by every leaderboard system" set for Spider 2.0, BIRD-CRITIC, BEAVER or LiveSQLBench. Computing one would require per-instance submissions from leaderboards, which are not public.
- I could not verify the 2026 BIRD-CRITIC, LiveSQLBench or BEAVER top scores from primary leaderboards. The sources conflict.
- There is no pass@k analysis for Spider 2.0 agents.
- The Spider 2.0-Snow ~97% top score has no date or methodology on the leaderboard page. It is unclear whether it reflects corrected gold queries or overfitting.

## Q2. Error taxonomies and their proportions

### Takeaway
Across studies, schema linking or grounding (wrong table or column, roughly 27–58% depending on the study) and logic/semantic misinterpretation (filters, aggregation granularity, joins, projection) dominate. Dialect and function errors matter most on warehouse benchmarks (about 10% on Spider 2.0). Ambiguity and gold-label errors make up a large, often uncounted share. NULL handling appears only as a small explicit category (for example, a "NULL output" type and an ascending-sort-with-NULL logic error).

### Cited Findings
**Spider 2.0 error analysis** (300 sampled failures, §4.2)
- Erroneous data analysis: 35.5% in total.
  - Intricate query planning (nesting, CTEs, set ops): 17.7%
  - Dialect function usage (for example DATE_TRUNC, ST_DISTANCE): 10.3%
  - Advanced calculation (NTILE, CORR, STDDEV): 7.5%
- Wrong schema linking: 27.6% in total (column 16.6%, table 10.1%).
- JOIN errors: 8.3%.
- Source: [Spider 2.0, arXiv 2411.07763v2](https://arxiv.org/html/2411.07763v2)

**Shen et al., "A Study of ICL-Based Text-to-SQL Errors"** (ECNU, arXiv 2501.09310, 2025-01-16; 7 categories, 29 types)
- Erroneous-query rate: 47.8% on BIRD and 26.8% on Spider (the introduction gives 37.3% overall).
- Among execution failures: schema errors 81.2%, syntax errors 18.8% (73/389). Over 40% of BIRD syntax errors are function hallucinations.
- Semantic errors: 30.9% overall (BIRD 36.1%, Spider 17.7%). Within these:
  - Projection errors: about 40% of semantic errors.
  - Incorrect table selection: 22.4% (BIRD), 35.0% (Spider).
- Convention errors (value specification, aggregation misuse): 13.4% (BIRD), 12.9% (Spider).
- Logic errors (implicit type conversion, = vs IN, ascending sort with NULL): 2.1%.
- "Not an error" cases are 15.4% of flagged queries. Gold errors make up 52.1% of these; other types are output format, max/min ambiguity and NULL output.
- Source: [arXiv 2501.09310](https://arxiv.org/html/2501.09310v1)

**Jin et al. annotation-error taxonomy** (share of erroneous examples; categories overlap; arXiv 2601.08778v3)

| Category | BIRD Mini-Dev | Spider 2.0-Snow |
|---|---|---|
| Data or schema misunderstanding | 57.8% | 57.9% |
| Question–SQL logic mismatch | 29.3% | 48.7% |
| Ambiguous question or output format | 29.7% | 23.7% |
| Domain-knowledge error | 10.7% | 11.8% |

- Re-evaluation on corrected data:
  - 16 agents' BIRD scores changed by −7% to +31% (relative).
  - Ranks shifted by up to 9 places; for example, CHESS moved from 7th to tied 1st (62% to 81%).
  - Spearman rank correlation between the original and corrected subsets was only 0.32.
- Source: [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)

**Spider 2.0-AIFunc** (2026, 85 sampled failures)
- Where all strong models fail: schema grounding 57% and predicate/filter 47% (often co-occurring), with annotation issues in 23%.
- Where at least one strong model succeeds: query logic (aggregation granularity, join scope) dominates at 40%.
- Where only open-source models fail: schema grounding and AI-function usage are about 32% each.
- Source: [arXiv 2607.06229](https://arxiv.org/pdf/2607.06229)

**Other taxonomies**
- NL2SQL-BUGs: 9 main categories and 31 subcategories of semantic errors, over 2,018 expert-annotated instances. — [arXiv 2503.11984](https://arxiv.org/abs/2503.11984)
- UniQL (2026): across dialects, value/filter and schema/reference errors dominate. Its "SQL logic" category covers executable queries with missing aggregation, grouping or ordering scope. — [UniQL, arXiv 2606.08018](https://arxiv.org/pdf/2606.08018) **[secondary: search summary]**
- "NL2SQL is a solved problem… Not!" (Floratou et al., Microsoft, CIDR 2024) argues that enterprise NL2SQL remains unsolved. It names complex schemata, ambiguous queries and the need for domain knowledge as problems that Spider and BIRD overlook. — [CIDR 2024](https://vldb.org/cidrdb/2024/nl2sql-is-a-solved-problem-not.html); [PDF](https://mail.vldb.org/cidrdb/papers/2024/p74-floratou.pdf). I found no quantitative breakdown in the summaries.

### Inferences
- Schema grounding and filter/predicate specification are the most persistent failures: they dominate the "all strong models fail" stratum. Aggregation and join logic separate strong models from weak ones.
- NULL handling is rarely a top-level category in these taxonomies. It is folded into logic or "NULL output" types. Its true share is likely undercounted, because execution-match evaluation on benchmark data often contains no NULL-sensitive rows.

### Gaps
- I found no study giving a stand-alone percentage for NULL-handling errors or GROUP BY errors in LLM SQL on a modern benchmark.
- I could not confirm the Arcwise BIRD audit post's methodology.
- I did not obtain the error-analysis appendices of BIRD-Interact, BIRD-CRITIC or BEAVER.

## Q3. Execution or syntax errors versus silent wrong-but-executable queries

### Takeaway
Most residual errors are silent. In NL2SQL-BUGs' analysis of CodeS, about 99% of errors on both BIRD and Spider were semantic, not execution failures. Execution feedback and repair fix syntax and schema errors well (52–70%) but semantic errors poorly (about 24–27%), and LLM repair often breaks correct queries.

### Cited Findings
- For the CodeS model, 168/170 errors (98.8%) on Spider and 658/667 errors (98.7%) on BIRD were semantic: the queries executed fine but returned the wrong result. — [NL2SQL-BUGs, arXiv 2503.11984](https://arxiv.org/abs/2503.11984) (KDD 2025)
- Shen et al. (2025): the best repair methods fixed 52–70% of syntax and schema errors, under half of logic and convention errors, and only 23.7–27.3% of semantic errors. Rule-based execution repair fixed just 9.5% of semantic errors.
  - Overall, methods fixed 10.9–23.3% of errors while introducing 5.3–40.1% new ones.
  - On MAC-SQL/BIRD, for example, LLM-Exe repaired 148 queries and mis-repaired 49.
  - Source: [arXiv 2501.09310](https://arxiv.org/html/2501.09310v1)
- SIRIUS-SQL: a runtime error exposes a syntax or type mismatch and an empty result hints at predicate drift. A wrong non-empty result gives no signal, and voting cannot reliably separate "different SQL, same output" from "same intent, different surface form." — [arXiv 2606.01246](https://arxiv.org/pdf/2606.01246)
- TAHOE (2026) separates compiler-caught syntax errors from execution-level semantic errors that "run successfully but return wrong data" and need execution feedback or human checks. — [arXiv 2606.12387](https://arxiv.org/pdf/2606.12387) **[secondary: search summary]**

### Inferences
- With modern models, execution feedback has already removed most hard errors. The residual error mass on BIRD and Spider is overwhelmingly silent and wrong (about 99% for a strong fine-tuned model). Tools that only use database error messages therefore cannot close the remaining gap; semantic verification is needed.

### Gaps
- I found no published syntax-versus-semantic split for frontier agents on Spider 2.0 or BIRD-Interact. On warehouse dialects (Snowflake, BigQuery), function and dialect errors are likely a larger share; Shen et al. found over 40% of BIRD syntax errors were function hallucinations.

## Q4. Detecting wrong SQL: verification, equivalence checking, LLM-as-judge

### Takeaway
LLM judges catch only about 75% of semantic errors and produce false positives on subtle semantics such as NULL. Formal equivalence checkers (SQLSolver, VeriEQL, QED) are sound only within limited SQL fragments, cover a minority of realistic query pairs, and have had their own soundness bugs. Execution-match evaluation itself misgrades queries because gold labels are wrong.

### Cited Findings
- On NL2SQL-BUGs, LLMs averaged 75.16% accuracy at detecting semantic errors. Gemini-2.0-Flash reached 76.81% overall but only 67.27% negative recall, meaning about one in three wrong queries passed as correct. — [arXiv 2503.11984](https://arxiv.org/abs/2503.11984)
- "Can the Rookies Cut the Tough Cookie?" (arXiv 2412.05561, Dec 2024):
  - The best formal tool, SQLSolver, could handle only 71% of Spider+DIN pairs and 30% of SQLEquiQuest pairs.
  - VeriEQL was prone to misclassification.
  - GPT-4 classified more than 80% of the SQLSolver-supported pairs correctly.
  - Source: [arXiv 2412.05561](https://arxiv.org/pdf/2412.05561) **[secondary: search summary]**
- Argus (arXiv 2510.06663):
  - With the prover disabled and an LLM judge in its place, all 20 collected DuckDB "bug" reports were false positives. One example: the judge called two queries equivalent although they differ when a column is NULL.
  - The paper also cites an incorrect equivalence proof by SQLSolver.
  - The VeriEQL paper reports that an early SQLSolver version wrongly proved two queries equivalent.
  - Sources: [arXiv 2510.06663](https://arxiv.org/html/2510.06663); [VeriEQL (OOPSLA 2024)](https://www.researchgate.net/publication/380190729_VeriEQL_Bounded_Equivalence_Verification_for_Complex_SQL_Queries_with_Integrity_Constraints) **[partly secondary]**
- VeriEQL is bounded: it proves equivalence only up to N tuples per table. One 2026 RL paper uses a bound of 2 and treats VeriEQL as a secondary check because it can return inconclusive verdicts. — [arXiv 2603.20004](https://arxiv.org/pdf/2603.20004) **[secondary]**
- Execution-based scoring breaks down on noisy gold labels: on corrected BIRD data, agent ranks shifted by up to 9 places and Spearman correlation fell to 0.32. — [arXiv 2601.08778v3](https://arxiv.org/html/2601.08778v3)
- "Fundamental Challenges in Evaluating Text2SQL Solutions and Detecting Their Limitations" (arXiv 2501.18197) argues that execution accuracy has systematic false positives and false negatives. — [arXiv 2501.18197](https://arxiv.org/html/2501.18197v1). I did not extract specific numbers.
- An LLM-based equivalence evaluator has been proposed as an alternative to execution accuracy (arXiv 2506.09359). — [arXiv 2506.09359](https://arxiv.org/pdf/2506.09359). Headline numbers unconfirmed.

### Inferences
- The undetected-wrong rate is substantial at every layer:
  - LLM judges miss about 25–33% of semantic errors.
  - Execution-match on a small benchmark database misses NULL, duplicate-row and empty-table cases where wrong queries happen to agree with gold on the test data.
  - Formal checkers abstain on roughly 30–70% of realistic pairs.
- This supports bounded, constraint-aware verification (counterexample generation over small instances that include NULLs, duplicates and empty tables) as a complement to LLM judges. However, the cited work shows that such tools need broad SQL coverage and careful handling of soundness.

### Gaps
- I found no study measuring, end to end, what fraction of agent-produced wrong SQL in production (Snowflake, Databricks, dbt, Google Cloud) goes undetected. Industry blogs found in this pass did not give quantitative numbers.
- I did not obtain QED coverage or soundness numbers in this pass.
- I found no direct comparison of LLM judges and VeriEQL or SQLSolver on agent outputs from Spider 2.0 or BIRD.
