#!/usr/bin/env python3
"""lloom_style.py — 原始三张冻结图的样式令牌（逐字保留）+ 少量排版辅助。

为什么存在：reproduce_original.py 已证明这三张图的 SHA-256 可逐字节复现，
说明下面的令牌就是「原始生成方式」本身。candidates/A 下所有新图共用这套令牌，
保证与冻结三图同一视觉语言（同底色、同面板色、同调色板、同字体）。

调色板语义（全目录统一）：
  TEAL   #4ecca3  LLooM P2 / 弱模型(weak) / easy 带 / 成本柱
  RED    #e94560  Always Strong / 强模型(strong) / hard 带
  YELLOW #f5c518  Best Single / 中模型(mid) / medium 带 / 探索性标记
  GRAY   #8d99ae  对照组（成本匹配随机）
  PURPLE #a471c9  对照组（占比匹配随机）
  SLATE  #555f6e  Oracle（事后上界）/ 次级面板
"""
from __future__ import annotations

import csv
import json
from pathlib import Path

import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt
from matplotlib import rcParams

HERE = Path(__file__).resolve().parent          # benchmarks/showcase/figures/candidates/A
SHOWCASE = HERE.parents[2]                      # benchmarks/showcase
BENCH = SHOWCASE.parent                         # benchmarks
FD = SHOWCASE / 'figure_data'                   # 冻结绘图数据（只读）

# ── 原始令牌（与 reproduce_original.ORIGINAL_STYLE 逐字一致）──────────────────
BG, PANEL = '#1a1a2e', '#16213e'
EDGE, TEXT, TICK = '#e0e0e0', '#e0e0e0', '#c0c0c0'
NOTE = '#f0f0f0'                                 # 原图的标注文字色
TEAL, RED, YELLOW = '#4ecca3', '#e94560', '#f5c518'
GRAY, PURPLE, SLATE = '#8d99ae', '#a471c9', '#555f6e'

ORIGINAL_STYLE = {'figure.facecolor': BG, 'axes.facecolor': PANEL,
                  'axes.edgecolor': EDGE, 'axes.labelcolor': TEXT, 'text.color': TEXT,
                  'xtick.color': TICK, 'ytick.color': TICK, 'font.size': 10,
                  'axes.titlesize': 11, 'figure.dpi': 150}

# 字体：拉丁/数字沿用原图的 DejaVu Sans；CJK 逐字回退（示意图用中文标注）
FONT = ['DejaVu Sans', 'Hiragino Sans GB', 'Arial Unicode MS',
        'PingFang SC', 'Noto Sans CJK SC', 'Microsoft YaHei']
EXPORT_DPI = 200


def use() -> None:
    """应用原始样式 + 为 PPT 可读性做的最小增量（字号、网格、图例无框）。"""
    rcParams.update(ORIGINAL_STYLE)
    rcParams.update({'font.family': FONT, 'font.size': 11, 'axes.titlesize': 12,
                     'axes.titleweight': 'bold', 'axes.grid': True,
                     'grid.alpha': 0.25, 'axes.axisbelow': True,
                     'legend.frameon': False, 'svg.fonttype': 'path'})


def J(path: Path) -> dict:
    return json.loads(Path(path).read_text(encoding='utf-8'))


def csvrows(name: str) -> list[dict]:
    with (FD / name).open(encoding='utf-8') as f:
        return list(csv.DictReader(f))


def _wrap_mixed(text: str, max_units: int) -> list[str]:
    """按显示宽度折行：CJK / 全角字符记 2 单位，其余记 1 单位（8.5pt 下每英寸约 15 单位）。
    优先在空格处断行；纯中文行没有空格，允许任意处断。"""
    wide = lambda ch: 2 if ord(ch) > 0x2E7F else 1  # noqa: E731
    lines, cur, last_space = [], '', -1
    for ch in text:
        if sum(map(wide, cur)) + wide(ch) > max_units and cur:
            if last_space > 0:
                lines.append(cur[:last_space].rstrip())
                cur = cur[last_space + 1:]
            else:
                lines.append(cur.rstrip())
                cur = ''
            last_space = -1
        cur += ch
        if ch == ' ':
            last_space = len(cur) - 1
    if cur.strip():
        lines.append(cur.rstrip())
    return lines


def frame(fig, title: str, sub: str, foot: str, top=0.80, bottom=0.19,
          left=0.065, right=0.985) -> int:
    """左对齐标题 + 副标题 + 底部来源注；为三者预留画布边距。

    脚注按图宽自动折行（中英文混合宽度），返回折行后的行数。"""
    fig.subplots_adjust(left=left, right=right, top=top, bottom=bottom)
    fig.text(0.012, 0.975, title, fontsize=15.5, fontweight='bold', color=NOTE,
             ha='left', va='top')
    fig.text(0.012, 0.905, sub, fontsize=11, color=TICK, ha='left', va='top')
    max_units = int(fig.get_size_inches()[0] * 15.0)
    lines: list[str] = []
    for para in foot.split('\n'):
        lines.extend(_wrap_mixed(para, max_units) or [''])
    fig.text(0.012, 0.018, '\n'.join(lines), fontsize=8.5, color=TICK, ha='left', va='bottom',
             linespacing=1.55)
    return len(lines)


def panel(ax, text: str) -> None:
    ax.set_title(text, loc='left', fontsize=12, color=NOTE, pad=10)


def canvas(w: float, h: float):
    """示意图画布：一根铺满的 0–1 坐标轴（axis off），返回 (fig, ax)。"""
    fig = plt.figure(figsize=(w, h))
    ax = fig.add_axes([0.015, 0.05, 0.97, 0.79])
    ax.set_xlim(0, 1)
    ax.set_ylim(0, 1)
    ax.axis('off')
    return fig, ax


def save(fig, path) -> None:
    """同时导出 PNG（投影清晰度）与 SVG（可在 PPT 内无损缩放）。"""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    fig.savefig(path.with_suffix('.png'), dpi=EXPORT_DPI, facecolor=BG)
    fig.savefig(path.with_suffix('.svg'), facecolor=BG)
    plt.close(fig)
    print(f'  ✓ {path.relative_to(SHOWCASE.parent.parent)}.png/.svg')
