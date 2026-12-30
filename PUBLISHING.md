# OpenIDEA CodeRelay 打包

- 插件 ID：`localdev.relay-completion`（为兼容已安装版本而保留）
- 发布者：`localdev`（社区注册表草稿中的发布者命名空间）
- 私钥：放在仓库之外；不要提交或上传。

当前工作区准备的是 **v0.1.8 候选版**。先运行测试并构建组件，然后在 PowerShell 中使用已核对身份的发布者密钥打包：

```powershell
openidea-plugin pack . --key $key --publisher localdev --out .\localdev.relay-completion-0.1.8.oiplugin
openidea-plugin check .\localdev.relay-completion-0.1.8.oiplugin
```

不要对已有密钥再次运行 `keygen`，也不要猜测要使用哪个密钥文件。版本号需与 `plugin.toml` 中的版本一致。打包和本地验证不等于发布；上传 GitHub Release、修改社区注册表 PR 或发布市场版本需要单独确认。安装候选版前，请注意 `plugin.toml` 和 README 中说明的同源重定向限制。