<div align="center">

# NBS Fractal

[![Crates.io Version](https://img.shields.io/crates/v/nbs-fractal?style=flat-square&logo=rust&labelColor=363a4f&color=f5a97f)](https://crates.io/crates/nbs-fractal)
[![Crates.io Dependents](https://img.shields.io/crates/dependents/nbs-fractal?style=flat-square&logo=rust&labelColor=363a4f&color=ee99a0)](https://crates.io/crates/nbs-fractal/reverse_dependencies)
[![GitHub last commit](https://img.shields.io/github/last-commit/omninbs/nbs-fractal?style=flat-square&logo=github&labelColor=363a4f&color=f5bde6)](https://github.com/omninbs/nbs-fractal/activity)
[![GitHub Repo stars](https://img.shields.io/github/stars/omninbs/nbs-fractal?style=flat-square&logo=github&labelColor=363a4f&color=c6a0f6)](https://github.com/omninbs/nbs-fractal)
[![Rust](https://img.shields.io/badge/Rust-000?style=flat-square&logo=rust&labelColor=363a4f&color=f5a97f)](https://www.rust-lang.org/)
[![NBS编辑器 | MiauNoteBlock](https://img.shields.io/badge/NBS%E7%BC%96%E8%BE%91%E5%99%A8-MiauNoteBlock-ee99a0?style=flat-square&labelColor=363a4f)](https://webnbs.com)

简体中文 | [English](README.md)

**NBS Fractal** 是一个用 Rust 编写的命令行工具<br/>
**把 NBS 歌曲文件（NBS）自动转成 Minecraft 红石音乐投影文件（litematic）**

它的核心不是"逐音符摆方块"，而是**分析乐曲中重复的结构**
<br/>用形式还原（Formal Reduction）找到旋律中反复出现的模式，再用几种精心设计的布局把音符装进最小的空间里。

</div>

## 🖼️ 效果展示

<table>
<tr>
<td align="center" width="50%"><img src="docs/pics-Illusionary%20Daytime.webp" alt="Illusionary Daytime" >Illusionary Daytime</td>
<td align="center" width="50%"><img src="docs/pics-Moog%20City.webp" alt="Moog City" >Moog City</td>
</tr>
<tr>
<td align="center" width="50%"><img src="docs/pics-星茶会.webp" alt="星茶会" >星茶会</td>
<td align="center" width="50%"><img src="docs/pics-人是猫.webp" alt="人是猫" >人是猫</td>
</tr>
<tr>
<td align="center" width="50%"><img src="docs/pics-Passion.webp" alt="Passion" >Passion</td>
<td align="center" width="50%"><img src="docs/pics-His%20Theme.webp" alt="His Theme" >His Theme</td>
</tr>
</table>
<div align="center">

*以上均为本工具生成的投影实机效果。*

</div>

## 📖 核心概念

| 术语 | 通俗解释 |
| --- | --- |
| NBS | Note Block Studio 的歌曲文件格式，红石音乐圈的乐谱文件 |
| TEC（平移等价类，Translation Equivalence Class） | 乐曲中 "形状相同、只是整体平移了时间" 的**重复片段**。比如一段旋律副歌出现了两次，它们就属于同一个 **TEC**。本工具的数学核心就是找出并复用这些重复 |
| litematic | [Litematica 投影 mod](https://modrinth.com/mod/litematica) 使用的蓝图文件格式，生成后可直接导入游戏粘贴建造 |
| 红石 tick 与游戏 tick | Minecraft 中红石元件每 0.5 秒更新一次，而游戏本身每 0.05 秒更新一次。支持 20 t/s 意味着能还原更快的节奏 |

## ✨ 它能做什么

提供两个命令行程序、七个功能：

**`nbs-fractal` —— 布局生成**

| 子命令 | 功能 |
| --- | --- |
| `compact` | 紧凑布局：把音符流密集打包成变长结构，不留空隙，占地最小 |
| `linear` | 线性布局：可折叠的时间轴 + 侧分支，每条主干带一路分支，支持 20 t/s |
| `fishbone` | 鱼骨布局：形似鱼骨的时间轴，每条主干带三路分支 |
| `torrent` | 瀑布布局：逐 tick 排列的切片隧道，可完整还原音量（volume）与声像（panning） |
| `tapped` | 抽头延迟线布局（tapped delay line）：TEC 的直接描述性结构，用一个延迟线控制重复模式，播放单元用紧凑布局 |
| `decompose` | 自动把 NBS 歌曲分解为一个个 TEC 组，输出为 NBS 文件 |
| `match` | 用手动给定的匹配规则（match rules）分解 TEC，适合精细控制 |

**`nbs-fractal-tec` —— TEC 分析**

| 子命令 | 功能 |
| --- | --- |
| `scan` | 在层数预算内扫描最优的重复结构匹配规则，输出的结果可直接喂给 `match -r` |
| `verify` | 校验匹配规则与 TEC 组的正确性 |

## 🚀 开发

```bash
cargo install nbs-fractal --version ">=0.1.2, <0.2.0"
```

## 🍉 快速上手

```bash
# 把一首 NBS 歌转成紧凑布局的投影文件
nbs-fractal compact song.nbs output.litematic

# 自动分析歌曲中的重复结构（TEC），拆分保存
nbs-fractal decompose song.nbs decomposed.nbs

# 用扫描出的规则构建抽头延迟线布局
nbs-fractal-tec scan song.nbs rules.txt
nbs-fractal match song.nbs out.nbs -r 4,8 -r 16,24
nbs-fractal tapped out.nbs output.litematic
```

每个子命令都有丰富的参数（换行间隔、中继器延迟、层间距、地板平台等），运行 `nbs-fractal <子命令> --help` 查看全部选项。

## 📚 文档

完整的教程与概念讲解请看 **[kemya Book](https://book.kemya.net/)**。

## 📌 本工作的范围

本 crate 的主体是**重复结构的分析与重构**。它是形式还原研究的一个分支——重复的形式规则相对直观，但作为形式规则的一种，它并不代表形式还原的全部。

由于本 crate 已具备结构生成能力，顺带实现了几种传统音符盒音乐的简单结构化布局，纯粹用于测试框架的适用广度，并非后续维护与开发的重点。

## 👥 贡献者

完整名单见 [CONTRIBUTORS.md](CONTRIBUTORS.md)。

## 📜 开源许可证

本项目基于 [AGPL-3.0-or-later](LICENSE) 许可证发布。