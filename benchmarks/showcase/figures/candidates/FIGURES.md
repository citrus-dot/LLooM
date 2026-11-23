# LLooM Bench 图集 · 生成方式与逐图解读

> 生成日期：2026-11-23。位置：`benchmarks/showcase/figures/`。
> 数据规则：**所有数字都来自冻结文件，脚本只做渲染，不产生任何数值**。
> 冻结产物（`figures/` 三张 PNG + `figure_data/` 三份 CSV）被 `showcase_manifest.json` SHA-256 锁定并由 CI 的 `replay_check` 校验，因此本次新图**全部放入 `figures/candidates/`，不覆盖冻结层**。

---

## 〇、现有三张冻结图（figures/ 根目录）的来历

| 项 | 内容 |
|---|---|
| 生成方式 | matplotlib 3.11 脚本渲染，**不是提示词/AI 生图**。当时脚本为内联执行未入库；本次补齐的可复跑脚本在 `candidates/A-refined/render_figures_a.py` |
| 风格 | 深色主题（`#0f1424` 底 / `#161d33` 面板），Helvetica Neue → Arial 字体栈 |
| 数据 | 只读 `figure_data/*.csv` 与冻结报告 JSON |
| 校验 | 每张 PNG 的 SHA-256 记录在 `showcase_manifest.json`，CI 逐字节校验 |

三张图的内容与读法见 `../../showcase_report.md`；旧版视觉缺陷（图1 轴被 Oracle 拉伸、图2 三根重复柱、图3 大色块刺眼、跨图颜色语义混用）由本次方向 A 精修修复。

---

## 一、方向 A · 精修数据图（`candidates/A-refined/`）

**定位**：想升级替换冻结三图时的直接候选。保留数据与结论，修复视觉缺陷并补 CI 可视化。

**渲染命令**（纯离线，读冻结文件）：

```bash
/Users/orange/.cache/lloom-figvenv/bin/python \
  benchmarks/showcase/figures/candidates/A-refined/render_figures_a.py
# 输出 routerbench_quality_cost_refined.{png,svg,pdf} 等三套九个文件
```

**设计令牌**（写死在 `render_figures_a.py` 顶部）：

- 深色：`BG #0f1424` / `PANEL #161d33` / 网格 rgba(255,255,255,0.07) / 文字 `#e8ecf5` / 次要 `#9aa5bd`
- 三套分离调色板（修旧图混色缺陷）：策略色（P2 `#3ddc97`、Best Single `#f5b544`、Always Strong `#ff5d73`、对照 `#8b96b3`/`#8b7cf6`、Oracle 空心 `#6b7899`）；层级色（weak `#60a5fa` / mid `#a78bfa` / strong `#f472b6`）；预算明度编码（P1536 slate `#6f7fa3` / P4096 浅 `#e8ecf5`）
- 内置**布局审计器**（自动检测文字越界/重叠），当前 **layout problems: 0**

**逐图解读**：

| 图 | 内容 | 来源 | 读法 |
|---|---|---|---|
| `routerbench_quality_cost_refined` | 面板A：五策略散点放大到实际区间（0.64–0.96 m$）+ Oracle inset 全局视野；面板B：四条冻结 bootstrap CI 森林图 | `figure_data/routerbench_v02_frontier.csv` + `v02_test_report.json` 的 `bootstrap_ci`（P2 的 CI 十字须由脚本从 JSON 现算） | P2 的成本须落在 Always Strong × (1−saving CI) 区间 → 省 13.46% [12.20,14.73]；retention CI 含 1.0 → 质量不降；Best Single→P2 支配箭头 + 注记；Oracle 可见但不挤压主轴 |
| `systembench_composition_refined` | 面板A：成本横条 + B4 的 CI 须 + completion/Q_node 文字列；面板B：makespan range plot（median ● / mean ⎯ / whisker→p90） | `figure_data/systembench_v01_composition.csv` + `v01_report.json` 的 `routing_d_cost` CI [−26.59, −5.16] | B4 的 CI 须整段在 B3 左侧 → 省 14.95% 显著；completion 三策略相同故不画重复柱；B2 的 p90 须伸到 3500ms 而 B3/B4 缩成一点 → 并行把 p90 也压平 |
| `semantic_protocol_sensitivity_refined` | 面板A：斜率图（tier 均分 P1536→P4096 排名翻转）；面板B：截断率（预算明度编码）；面板C：winner 堆叠柱 + agreement 括线 | `figure_data/semantic_protocol_sensitivity.csv` + `s12_5_protocol_stability.json` tier_means + `semantic_outcomes_l1.jsonl` 重算 agreement 16/32 | 斜率图 weak 从 0.933（第1）掉到 0.833（第3）→ **排名翻转一眼可见**；截断 94.4%→55.6%（probe）/ 97%→82.8%（L1）；agreement probe 4/6、L1 16/32；EXPLORATORY 徽章在右上 |

**修复清单**（相对旧三图的缺陷）：①图1 轴拉伸/标签压边 → 放大主面板 + Oracle inset；②图1 无 CI → 加十字须 + 森林图；③图2 三根重复柱 → 文字列；④图2 无分位数 → median/p90/mean 三层标记；⑤图3 大色块 → 明度编码 + 斜率图；⑥跨图颜色语义混用 → 三套调色板分离；⑦渲染代码未入库 → 脚本落仓可复跑。

---

## 二、方向 B · 证据账本海报（`candidates/B-editorial/`）

**定位**：一页讲完全部核心证据，适合立项演示首屏、README 头图、汇报封面。

**生成方式**：`render_ledger.py`（Python 读冻结 JSON 现算数字 → 拼装 HTML 字符串）→ Edge 无头截图 PNG。

**风格**：深色编辑风（evidence ledger）——衬线大标题「把每一张图都做成**可复核**的证据」，六个格子各承载一个数字，每格带「来源」行直书文件名与统计口径。

**六格内容**（数字全部由脚本从冻结文件现算）：

| 格 | 核心数字 | 来源 |
|---|---|---|
| 01 · RouterBench v0.2 | −13.46% [12.20, 14.73] · retention 1.0005 | `v02_test_report.json` |
| 02 · 诚实边界 | Best Single 0.6053 / $0.000674 支配 P2（0.5863 / $0.000821） | `v02_test_report.json` + `bench.rs Strategy::BestSingle` |
| 03 · SystemBench v0.1 | −14.95% [−26.59, −5.16] · makespan 2185→500ms（simulated） | `v01_report.json` |
| 04 · 协议敏感性 | probe agreement 4/6 · L1 16/32 · 截断 94.4→55.6% | `s12_5_protocol_stability.json` + L1 jsonl 重算 |
| 05 · L2 partial | 119/180 · 49 已评 · NOT FOR HEADLINE | `semantic_outcomes_l2.jsonl` 现算 |
| 06 · 可复核性 | replay_check 31/31 · Rust 180 tests | `offline_replay_check.json` + cargo test 实测 |

**维护**：数字过时重跑 `render_ledger.py` 即自动更新（脚本从冻结文件现算，无手工数字）。

---

## 三、方向 C · 证据体系架构图（`candidates/C-architecture/`）

**定位**：讲「证据从哪来、怎么处理、分成哪些等级」，适合给合作者/评审建立全局认知。

**生成方式**：`render_architecture.py`（写静态 HTML）→ Edge 无头截图 PNG。

**四层结构**：

1. **数据来源**：LLMRouterBench（27,034 × 541,152）、RouterBench 0-shot（36,497 × 401,467，legacy）、PlanningBench/PlanBench（467+1,901，无 score/cost）、DashScope 实时采集（198+119 cells）
2. **处理流水线**：导入归一化 → 确定性切分（哈希桶 20/80 seed 3407）→ 选池定策（calibration tournament → R7+P2）→ exact binding → 标注修复
3. **三条评测轨道**：RouterBench v0.2 FROZEN / SystemBench v0.1 FROZEN / S12 EXPLORATORY——各自的 headline 数字与边界
4. **证据分级**：TIER A 冻结主证据 / B 诊断 / C partial / D 未测

**读法**：从上到下是「数据 → 处理 → 测量 → 分级」的证据生产链；每张卡都带规模数字与协议参数；每层标题右侧标注对应身份（FROZEN / EXPLORATORY）。

---

## 四、方向 D · 交互看板（`candidates/D-interactive/bench-dashboard.html`）

**定位**：浏览器打开的动态版本，三个 tab 分别对应三条轨道，条形图带入场动画。

**打开方式**：`open benchmarks/showcase/figures/candidates/D-interactive/bench-dashboard.html`（纯静态单文件，无外部依赖）。

**内容**：
- RouterBench tab：六策略质量条形（Best Single 最长、P2 绿色、Oracle 灰）+ 四张 KPI 卡
- SystemBench tab：四策略成本条形（B4 绿、B2/B3 红、O1 灰斜纹感）+ KPI
- S12 tab：probe tier 均分条形 + agreement/partial KPI

**注意**：D 是 HTML 交互件，不参与 manifest hash 校验（只有 A/B/C 的 PNG/SVG/PDF/PNG 会），更新数据重开页面即可。

---

## 五、验证与维护

```bash
# 冻结层未破坏确认（新图在 candidates/ 不触碰 manifest）
python3 benchmarks/showcase/audit/replay_check.py   # 预期 31/31 PASS
# A 方向图重渲染（读冻结文件，纯离线）
~/.cache/lloom-figvenv/bin/python benchmarks/showcase/figures/candidates/A-refined/render_figures_a.py
# B 海报 / C 架构图重渲染 + 截图
python3 benchmarks/showcase/figures/candidates/B-editorial/render_ledger.py
python3 benchmarks/showcase/figures/candidates/C-architecture/render_architecture.py
# Edge 无头截图（示例）
"/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge" --headless=new \
  --user-data-dir=/tmp/lloom-figtest/profile --force-device-scale-factor=2 \
  --window-size=1280,1400 --screenshot=<out.png> "file://<html 绝对路径>"
```

维护规则：`candidates/` 下的图是**提案**，冻结层 `figures/` 三张图的替换需走 34 号勘误流程（改 CSV → 重渲染 → 更新 manifest hash → replay_check 全绿 → 勘误 commit）。
