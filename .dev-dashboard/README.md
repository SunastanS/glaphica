# Glaphica 开发仪表盘

直接打开 `index.html`，不需要服务器或联网。首页为能力进展，第二视图为性能。

用户已确认六个模块和五列表项，并明确 Lua 插件应覆盖笔刷、图像图、工具与界面。完整创作流程、首发平台和设备仍待确定，故 `baseline.confirmed=false`；页面仅盘点已列条目，不显示全产品完成百分比。

`dashboard.json` 是唯一编辑入口，`dashboard.snapshot.json` 与 `index.html` 由构建生成。`template.html` 基于已安装 skill 的模板，补充固定五列表、未确认范围的计数显示和性能关注项。`performance.questions` 只记录指标说明、下一步和关联条目；真实测量写入 `performance.runs`。

更新前先读取状态和快照，并保留此刻的 SHA：

```sh
sha256sum .dev-dashboard/dashboard.snapshot.json
```

完成状态编辑后，传入先前读取的 SHA：

```sh
python3 .dev-dashboard/build.py --expected-snapshot <读取时的SHA256>
```

构建调用 `~/.codex/skills/developer-dashboard/scripts/dashboard.py` 的校验与发布 API，使用项目自己的模板。若配置了 `CODEX_HOME`，从该目录查找已安装 skill。没有该工具时，构建脚本仅支持 SHA 与验收身份均未变化的普通进展发布；范围迁移仍须使用完整发布器。

改变模块、条目标题、验收标准或权重时，按用户确定的范围显式迁移：递增 `baseline.version`，使用 `--rebaseline --reason "变更原因" --authorization "用户授权依据"`，保留历史。不要在冲突后只刷新 SHA 再覆盖。

`evidence/initial-review.md` 明确区分此前测试观察和本次源码核对；`source-manifest-initial.json` 保留初始工作树身份，`source-manifest.json` 标识最新核验的未提交代码。`evidence/brushes-2026-11-07/` 保存六种笔刷的实际输出、生成代码、源码身份与本轮验证结果。当前无本版 benchmark 或 profile，旧笔刷耗时不会作为本版测量。

开发取得实质进展、验收、阻塞或用户决定后，由主 agent 更新此目录；不是无人运行的监控服务。
