# LLooM Bench 图集 · A 方向（candidates/A）

> 生成：2026-11-24。渲染环境：`~/.cache/lloom-figvenv/bin/python`（matplotlib 3.11.2）。
> **数据规则：所有数字在渲染时从冻结文件现算，脚本里没有手填数值。**
> 冻结三图（`figures/` 根目录）被 manifest SHA-256 锁定、CI 校验——本目录所有图都是候选/补充素材，不触碰冻结层。

---

## 〇、复现基线：`reproduce_original.py`

从会话记录找回当初的渲染代码（rcParams、色值、布局逐字保留），渲染到临时目录后与冻结 manifest 的 SHA-256 **逐字节比对**：

```bash
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/reproduce_original.py
# 预期：三张全部「逐字节一致」（routerbench / systembench / semantic）
```

这一步证明了「原始生成方式已被准确找回」——下面所有新图都共用这套样式令牌（`lloom_style.py`）。

**共享样式**（`lloom_style.py`）：深色底 `#1a1a2e` / 面板 `#16213e`；策略调色板 teal `#4ecca3`（LLooM P2 / weak / easy）· red `#e94560`（Always Strong / strong / hard）· yellow `#f5c518`（Best Single / mid / medium）· 对照灰紫 · Oracle slate；中文标注用 Hiragino Sans GB 逐字回退；每图导出 PNG（200dpi，投影清晰）+ SVG（PPT 内无损缩放）。

---

## 一、核心三图精修版（`core/`，render_core.py）

与冻结三图**数据与结论完全一致**，只修排版缺陷与补不确定度。修复清单：图1 的 Oracle 轴拉伸→放大主面板+缩略图；无 CI→十字须+森林图；图2 的指标色冲突→统一策略色；三根重复柱→文字列；图3 的红黄双重含义→预算明度编码。

| 文件 | 内容与读法 | 数据来源 |
|---|---|---|
| `01_routerbench_quality_cost` | 面板A：五策略散点（放大到 0.64–0.96 m$ 区间）+ P2 的 95% CI 十字须（成本须=AS×(1−saving CI)，质量须=AS×retention CI，由 JSON 现算）+ Best Single→P2 支配箭头 + Oracle 缩略图；面板B：四条冻结 bootstrap CI 森林图 | `figure_data/routerbench_v02_frontier.csv` · `v02_test_report.json` runs + bootstrap_ci |
| `02_systembench_composition` | 面板A：成本横条（B2/B3/B4/O1）+ B4 的 95% CI 须（[−26.59%, −5.16%]）+ completion/Q_node 文字列；面板B：makespan range plot（median ● / mean \| / whisker→p90） | `figure_data/systembench_v01_composition.csv` · `v01_report.json`（summary / routing_gain / bootstrap_ci）· 节点数从 system_cases.jsonl 现算 |
| `03_semantic_protocol_sensitivity` | 面板A：斜率图（weak 0.933→0.833 排名翻转）+ 面板B：截断率（明度=预算宽窄）+ 面板C：winner 堆叠柱 + agreement 括线（4/6 与 16/32，后者从 L1 jsonl 重算） | `figure_data/semantic_protocol_sensitivity.csv` · `s12_5_protocol_stability.json` · `semantic_outcomes_l1.jsonl` |

```bash
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/render_core.py
```

---

## 二、统计图（`stats/`，render_stats.py）—— PPT 数据页

每张只回答一个问题、**标题即结论**；中文标注。

| 文件 | 标题（结论） | 内容 | 数据来源 |
|---|---|---|---|
| `s1_router_selection` | P2 只把 9.6% 的题交给弱模型，就省下 13.46% 成本 | 六策略的模型分配堆叠条（弱/中/强占比）+ 质量/成本两列 + Oracle 行的「路由器尚可争取的空间」标注 | `v02_test_report.json` runs.*.selection_dist / quality_mean / cost_mean |
| `s2_router_vs_random` | 同样的花费下，路由比随机分派多答对 2.52 个百分点 | 面板A：P2/成本匹配随机/占比匹配随机的质量柱 + Always Strong 与 Best Single 参照线；面板B：两条质量差的 CI 森林图（均不含 0） | `v02_test_report.json` runs + bootstrap_ci.quality_delta_vs_* |
| `s3_context_compression` | 给路由器更多上下文，可选模型空间反而压缩到约 1/5 | 面板A：R1 vs R2 的 band 分布堆叠柱（hard 56.0%→91.4%）；面板B：多模型可选占比 44.0%→8.6%（×0.19） | `band_coverage_v02.json` views + routing_context_compression |
| `s4_testset_composition` | 冻结测试集由什么构成：22 个数据集、12,345 道题 | 按数据集的题数横条图，颜色=评分方式（accuracy 16 个 / LLM-judge 4 个 / 其他 2 个） | `v02_test_report.json` per_dataset_p2.n + `source_manifest.json` scorer_groups |
| `s5_semantic_annotation` | 真实任务拆出来的子任务长什么样：175 个节点的标注统计 | 面板A：九种语义角色计数；面板B：独立 33 / 依赖 142 环形图（L1/L2 分层依据）；面板C：职责原子性（拆分前 126=104+22 复合 → 拆分后 175=104+71） | `system_cases_v02.jsonl` + `s12_composite_split.json` splits 记录（脚本内置交叉校验：split_provenance 数 == 拆分子节点数） |
| `s6_l1_role_heatmap` | 语义矩阵长什么样：角色 × 模型 × 输出预算下的平均得分 | 双热图（P1536/P4096）× 角色×模型均分 + 「全部角色」汇总行；EXPLORATORY 声明 | `semantic_outcomes_l1.jsonl`（judge_score 按 role/tier/profile 聚合） |

```bash
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/render_stats.py
```

---

## 三、示意图（`schematics/`，render_schematics.py）—— PPT 讲解页

讲「体系怎么运作」的四张流程图，中文标注、全部使用真实数字。

| 文件 | 内容 | 数据来源 |
|---|---|---|
| `d1_three_tracks` | 三层评测体系：L1 query 级（RouterBench）/ L2 workflow 级（SystemBench）/ L3 语义级（S12），每层带「轨道 / 核心数字 / 诚实边界」三列 | 各冻结报告 headline 数字 |
| `d2_lifecycle` | 一个节点的完整生命周期（真实案例 sb_v02_sem_030 连锁药房切换）：①拆解→②标注→③路由→④执行与评分，中段为 4 个节点的真实 band（hard/medium/hard/hard×3）与真实模型分配（intern-s1-mini / deephermes-3-8B / intern-s1-mini ×2），⑥聚合判定 | case 结构与 band_R1：`demo_case_sb_v02_sem_030.json`；模型分配：2026-11-23 route-batch 复算核对；单价：`model_pool_native.yaml` v2 |
| `d3_pipeline` | 证据生产流水线五环节：导入（sha256 门控）→ 确定性切分 → 选池定策 → exact binding → 冻结回放；两个产物（RouterBench / SystemBench）各带 CI | `source_manifest.json` row_counts / split · `Makefile` · CI workflow |
| `d4_evidence_tiers` | 证据分级 TIER A–D：每档的定义、适用声明、当前内容、限制 | `claims_and_limits.md` · `benchmark_contract.json` guardrails |

```bash
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/render_schematics.py
```

---

## 四、维护

```bash
# 重渲染（全部或按名选择）
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/render_core.py
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/render_stats.py [s1..s6]
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A/render_schematics.py [d1..d4]
# 冻结层完好性
python3 benchmarks/showcase/audit/replay_check.py    # 31/31 PASS
```

规则：`candidates/A/` 是提案素材；替换冻结层须走勘误流程（改 CSV → 重渲染 → 更新 manifest hash → replay_check 全绿 → 勘误 commit）。
