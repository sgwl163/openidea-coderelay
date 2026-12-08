# OpenIDEA CodeRelay 打包

- 插件 ID：`localdev.relay-completion`（为兼容已安装版本而保留）
- 发布者：`localdev`（本地发布命名空间，不沿用上游身份）
- 私钥：放在仓库之外；不要提交或上传。

构建并测试后，在 PowerShell 中创建自己的签名密钥，再打包验证：

```powershell
$key = Join-Path $env:USERPROFILE 'openidea-coderelay-publisher.key'
# 仅首次执行 keygen，后续发布复用同一密钥。
openidea-plugin keygen $key
openidea-plugin build
openidea-plugin pack . --key $key --publisher localdev
openidea-plugin check .\localdev.relay-completion-0.1.6.oiplugin
```

版本号需与 `plugin.toml` 中的版本一致。通过 OpenIDEA 的 **设置 → 插件 → 从磁盘安装插件** 检查名称、权限和签名。本地安装无须提交市场；如果以后要发布到市场，先确定自己的发布者命名空间，并按[官方发布文档](https://openidea.sh/zh/plugins/publishing/packaging)操作。