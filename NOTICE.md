# 许可与声明

**制作者**：LCH　|　**项目**：HiShare　|　**主页**：<https://github.com/SoulLinkIly/HiShare>

## 〇、本仓库是什么

本仓库是 [SoulLinkIly/HiShare](https://github.com/SoulLinkIly/HiShare)（作者 **LCH**）1.8.6 的**修改版**：
在其基础上调整了 Windows 桌面交互（屏幕边缘设备球、Win11 一级右键菜单、主题与图标、传输通知、日志降噪等），
改动清单见 [README「本仓库改了什么」](README.md#本仓库改了什么)。

- 上游部分：Copyright (c) 2026 LCH，按根目录 `LICENSE`（PolyForm Noncommercial 1.0.0）授权；
- 本仓库修改部分：Copyright (c) 2026 lehuaner，同样按 `LICENSE` 授权；
- 按许可要求，`LICENSE` 全文与文件开头那行 `Required Notice:` 必须随任何副本保留。

## 〇、本仓库是什么

本仓库是 [SoulLinkIly/HiShare](https://github.com/SoulLinkIly/HiShare)（作者 **LCH**）1.8.6 的**修改版**：
在其基础上调整了 Windows 桌面交互（屏幕边缘设备球、Win11 一级右键菜单、主题与图标、传输通知、日志降噪等），
改动清单见 [README「本仓库改了什么」](README.md#本仓库改了什么)。

- 上游部分：Copyright (c) 2026 LCH，按根目录 `LICENSE`（PolyForm Noncommercial 1.0.0）授权；
- 本仓库修改部分：Copyright (c) 2026 lehuaner，同样按 `LICENSE` 授权；
- 按许可要求，`LICENSE` 全文与文件开头那行 `Required Notice:` 必须随任何副本保留。

## 一、许可：个人免费，商业需授权

本项目以 **PolyForm Noncommercial License 1.0.0** 授权，英文条款全文见 [`LICENSE`](LICENSE)。
下面这份中文说明只是方便阅读的摘要，**以 `LICENSE` 的英文条款为准**。

### 免费使用（非商业用途，无需申请、无需告知）

- 个人在自己或家人的电脑上使用
- 学习、研究、实验、复现、业余爱好项目
- 慈善机构、教育机构、公共研究机构、公共安全与卫生机构、环保组织、政府机构使用

### 需要另行取得商业授权

- 在公司、个体工商户或任何组织内部使用，用于经营、生产或提高经营效率
- 打包进商品、随硬件出货、预装、捆绑分发
- 作为 SaaS、云服务、托管服务或远程服务的一部分提供
- 为客户交付项目、外包开发、集成进收费产品
- 以本项目为基础提供收费的技术支持、定制开发、培训

商业授权洽谈：**404979408@qq.com**

任何用途都必须保留 `LICENSE` 全文，以及文件开头那行 `Required Notice:`。

### 你可以做什么

- 自由复制、安装、卸载，不限台数
- 阅读、修改源码供自己使用
- 在非商业前提下把修改版分享给别人，但必须一并附上 `LICENSE` 与 `Required Notice`
- 不能转授权、不能把许可转让给别人

### 免责

软件按「现状」提供，不附带任何担保。传输中断、文件损坏、数据丢失的风险由使用者自行承担，
重要文件请自行留备份。

## 二、商标与隶属关系

「华为分享」「鸿蒙」「HarmonyOS」「华为」「iPad」「iPhone」分别是华为技术有限公司与
Apple Inc. 的商标或产品名称。

HiShare 是**独立的第三方互操作性实现**，与上述公司没有隶属、合作、赞助或背书关系。
名称与文档提到这些词，只是为了说明它能和什么设备互通，不表示任何官方身份或授权。
「HiShare」是本项目自选的名称，不含任何暗示隶属的意图。

## 三、代码来源

协议行为通过**与本机自有设备之间的正常通信**整理而来：抓包观察、逐字节比对帧结构、
对照设备侧公开日志。仓库不包含：

- 任何第三方的源代码、二进制、库或固件（图标资源例外，见下）
- 设备证书、私钥、账号凭据
- 任何真实会话的抓包数据（`*.jsonl` / `sessions/` 均不入库）
- 个人身份信息、内网地址、设备标识

关于图标资源：`src/src/hm_icons.bin`、`src/src/ball_icons_data.rs` 与
`src/assets/ball_icons_official/` 里的图形，是把 **HarmonyOS Symbol 官方符号**离线烘焙成
单色位图掩码的结果，仅用于文件类型 / 设备类型的界面标识。仓库**不包含** `HMSymbol.ttf`
字体文件本体，也不含华为的任何程序代码。这些图形的版权归华为技术有限公司所有；
本项目与华为无隶属关系，使用它们不表示任何官方授权或背书。

也不含任何绕过授权、破解或规避保护的功能。

## 四、第三方依赖

全部为 Rust 生态的 MIT / Apache-2.0 双许可组件（`aes-gcm`、`rsa`、`sha2`、`windows-sys` 等），
完整清单与版本见 `src/Cargo.lock`。本项目不链接任何 copyleft 组件。
