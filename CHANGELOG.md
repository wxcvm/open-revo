# 更新日志 (Changelog)

本文档记录 OpenRevo 项目的所有重大更新、功能特性、问题修复与硬件兼容性演进。
版本格式严格遵循 [语义化版本 2.0.0 (Semantic Versioning)](https://semver.org/lang/zh-CN/)。

---

## [Unreleased] - 待发布

### ✨ 新增 (Added)
- 
- 管理中心「防护与更新」新增 Windows 防护长期开关：先备份原值，再写入 Microsoft Defender 防病毒/实时保护策略并禁用相关服务启动类型；支持一键恢复和实际状态回读，篡改防护开启时不写入。

### ⚡ 优化 (Changed)
- 

### 🐛 修复 (Fixed)
- 
- 修复 AMD Radeon 核显设备上 OpenRevo 运行一段时间后自行退出的问题：部分驱动在 ADLX 初始化失败（返回无 AMD GPU）时会遗留 atiadlxx.dll 内部线程，旧逻辑每 10 秒重试一次初始化导致线程不断累积并最终在 atiadlxx.dll 内触发访问冲突。现在 ADLX 能力探测改在短生命周期帮助进程中执行，失败结果在进程内固定不再重试，GPU 遥测轮询也不再隐式初始化 ADLX，仅在显式打开 AMD 驱动图形面板时复用已建立的会话。

### 🛡️ 硬件与安全 (Security / Hardware)
- 

---

<!-- 历史版本发布记录将归档于下方 -->
