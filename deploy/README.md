# RedForge Studio 试点部署指南

本目录提供一套**可直接放到 Linux VPS 上运行**的 RedForge Studio 试点部署：
Docker 构建、Caddy 自动 HTTPS、Basic Auth 登录保护、持久化工作区、备份与升级/
排障步骤。部署包位于 `main` 分支（应用代码与 v1.0.0 相同；v1.0.0 标签本身早于
本部署目录提交，克隆/拉取时请使用 `main`）。

> English summary: this directory is a self-hosted pilot kit for RedForge Studio.
> Mode A (`setup.sh` + `docker-compose.yml`) is a one-command deployment for a
> VPS with free ports 80/443: it builds the image, hashes a Basic Auth password,
> generates a Caddyfile, and runs Studio behind Caddy with automatic HTTPS.
> Mode B (`docker-compose.behind-proxy.yml`) integrates with an existing
> Nginx/Caddy on the same Linux host; Studio binds only to host loopback
> `127.0.0.1:7878` and the existing proxy owns TLS and authentication.
> Studio itself has no built-in login or multi-tenant isolation; never publish
> port 7878 directly to the internet.

## 架构与安全边界

```text
浏览器
  │  https://redforge.你的域名  (HTTPS + Basic Auth)
  ▼
Caddy（自动证书、Basic Auth、安全响应头）       ← 方案 A 由 Compose 启动
  │  http://127.0.0.1:7878（容器网络命名空间内部回环）
  ▼
redforge gui --dir /srv/redforge（非 root uid 10001）
  │
  └── Docker named volume  redforge_workspace（代码、导出产物）
```

必须知道的事实：

- Studio **没有内置登录、权限、限流或多租户隔离**；认证必须由 Caddy/Nginx 等
  反向代理完成，或只监听本机再经反向代理访问。
- `redforge gui` 只监听 `127.0.0.1`，这正适合反向代理：不要把 7878 端口发布到
  公网，也不要把 `/api/save`、`/api/physical` 直接暴露出去。
- Studio 请求体上限为 4 MB；物理构建（尤其是时序协商兜底）可能耗时数十秒，反代
  需要较长的读取超时（本套配置为 Caddy 默认无超时 / Nginx 180 秒）。
- 试点阶段建议限制为**邀请制小范围**，不开放公开注册；定期备份工作区。

## 前置条件

- Linux VPS（建议 2 vCPU / 2 GB 内存起），已安装 Docker Engine 与该插件：
  `docker compose version` 可用。
- 一个（子）域名，例如 `redforge.example.com`，DNS A/AAAA 记录指向 VPS 公网 IP。
- 云安全组/防火墙放行 TCP 80、443（Let's Encrypt HTTP-01 需要 80；方案 A 的
  Caddy 同时使用 443/UDP 做 HTTP/3，建议一并放行）。
- 方案 A 需要 80/443 **空闲**。如果朋友的现有网站已经占用这两个端口，直接用
  [方案 B：接入已有 Nginx/Caddy](#方案-b接入已有-nginxcaddy)。

## 方案 A：独立部署（推荐，一条命令）

```bash
cd /path/to/redforge/deploy
sudo ./setup.sh --domain redforge.example.com --email you@example.com --user pilot
```

脚本会：

1. 检查 Docker / Compose 可用；
2. 交互式询问 Basic Auth 密码（留空则生成 20 位随机密码并只显示一次）；
3. 用 `caddy:2-alpine` 生成 bcrypt 哈希，写入 `Caddyfile.generated`（权限 600）；
4. 校验 Caddyfile；
5. 构建 `redforge` 镜像并启动 `redforge` + `caddy`（首次构建需几分钟）；
6. 打印访问地址、用户名、密码与健康检查命令，并最多等待 60 秒检查
   `https://域名/api/health`。

非交互示例（密码会进入当前进程环境和 shell 历史，谨慎使用）：

```bash
REDFORGE_PASSWORD='换成强密码' sudo -E ./setup.sh \
  --domain redforge.example.com --email you@example.com --user pilot
```

脚本参数：`--domain`、`--email`（可选，ACME 账户邮箱）、`--user`（默认 `pilot`）。
也支持环境变量 `REDFORGE_DOMAIN`、`REDFORGE_ACME_EMAIL`、`REDFORGE_USER`、
`REDFORGE_PASSWORD`。

部署完成后确认：

```bash
cd /path/to/redforge/deploy
docker compose ps
docker compose logs --tail=50 caddy
curl -u 'pilot:<密码>' https://redforge.example.com/api/health
# {"name":"redforge-studio","ok":true,"version":"1.0.0"}
```

然后浏览器打开 `https://redforge.example.com/`，输入 Basic Auth 账号即可。
工作区初始自带 `examples/` 示例工程。

> 若域名走 Cloudflare 代理（橙色云朵），HTTP-01 证书签发可能失败：试点阶段先把
> DNS 设为“仅 DNS”（灰色云朵），或改用 Cloudflare 的 SSL/TLS Full (strict) +
> 其他证书方案。先让 Caddy 成功拿到证书，再考虑开代理。

## 方案 B：接入已有 Nginx/Caddy

适用于朋友服务器上**已经运行网站并占用 80/443** 的情况。本方案不启动新的
Caddy 容器，只把 Studio 跑在宿主机回环 `127.0.0.1:7878`，由现有反代负责 HTTPS
和登录。

```bash
cd /path/to/redforge/deploy
docker compose -f docker-compose.behind-proxy.yml up -d --build
```

然后在已有反代中加一个子域名站点：

- **已有 Nginx**：参考 [`nginx-redforge.conf.example`](nginx-redforge.conf.example)。
  创建 Basic Auth 文件并 reload：

  ```bash
  sudo apt-get install -y apache2-utils
  sudo htpasswd -c /etc/nginx/redforge.htpasswd pilot
  # 把示例中的 server 块放进 /etc/nginx/conf.d/（改域名和证书路径）
  sudo nginx -t && sudo systemctl reload nginx
  ```

- **已有 Caddy**：参考 [`Caddyfile.behind-proxy.example`](Caddyfile.behind-proxy.example)，
  生成哈希后把站点块加入现有 Caddyfile 并 reload：

  ```bash
  docker run --rm caddy:2-alpine caddy hash-password --plaintext '换成强密码'
  # 编辑现有 Caddyfile，加入示例块（替换域名和哈希）
  caddy reload --config /etc/caddy/Caddyfile
  ```

注意：

- `docker-compose.behind-proxy.yml` 使用 host 网络，仅适用于 Linux 宿主机，且
  Studio 只绑定宿主机的 `127.0.0.1:7878`；请确认现有反代也在同一台宿主机（或能
  访问宿主回环的 host 网络）上，并确保宿主机的 `127.0.0.1:7878` 没有被其他程序
  占用（`redforge gui` 端口被占时会自动顺延，反代仍指向 7878 就会 502）。
- 如果你用宝塔/1Panel 等面板，把示例里的反代规则手工填进面板对应站点即可：
  上游 `http://127.0.0.1:7878`、开启 Basic Auth、`client_max_body_size 4m`、
  `proxy_read_timeout 180s`。
- 方案 B 的数据卷名为 `redforge-pilot-behind-proxy_redforge_workspace`，与方案 A
  的 `redforge-pilot_redforge_workspace` 相互独立。

## 日常运维

所有命令都在 `deploy/` 目录执行，且要与部署时使用同一套 compose 文件：

```bash
# 方案 A
docker compose ps
docker compose logs -f --tail=100
docker compose restart redforge
docker compose restart caddy
docker compose down            # 停止（保留工作区和证书卷）
docker compose up -d           # 重新启动

# 方案 B
docker compose -f docker-compose.behind-proxy.yml ps
docker compose -f docker-compose.behind-proxy.yml logs -f --tail=100
docker compose -f docker-compose.behind-proxy.yml down
docker compose -f docker-compose.behind-proxy.yml up -d
```

### 修改域名、用户名或密码

重新执行 `sudo ./setup.sh --domain ... --user ...`。脚本会覆盖
`Caddyfile.generated` 并重启 Caddy；工作区卷和证书卷保留。已有账号的旧密码
会立即失效。方案 B 则修改现有反代的配置/密码文件并 reload。

### 备份与恢复工作区

工作区是 Docker named volume；升级/重建容器不会丢，但删除卷（`down -v`）会清空。

方案 A 备份（`deploy/backups/` 已加入 `.gitignore`）：

```bash
cd /path/to/redforge/deploy
mkdir -p backups
docker run --rm \
  -v redforge-pilot_redforge_workspace:/data:ro \
  -v "$PWD/backups:/backup" \
  alpine sh -c 'tar czf /backup/redforge-workspace-$(date +%F-%H%M).tgz -C /data .'
```

恢复（先停服务，再清空卷内容并解包）：

```bash
cd /path/to/redforge/deploy
docker compose down
docker run --rm \
  -v redforge-pilot_redforge_workspace:/data \
  -v "$PWD/backups:/backup:ro" \
  alpine sh -c 'find /data -mindepth 1 -delete && tar xzf /backup/redforge-workspace-2026-12-29-1200.tgz -C /data'
docker compose up -d
```

方案 B 把卷名换成 `redforge-pilot-behind-proxy_redforge_workspace`，并使用
`docker compose -f docker-compose.behind-proxy.yml`。

### 升级

```bash
cd /path/to/redforge
git checkout main
git pull --ff-only
cd deploy
docker compose up -d --build --remove-orphans   # 方案 A
# 方案 B：docker compose -f docker-compose.behind-proxy.yml up -d --build
```

部署包在 v1.0.0 标签之后才加入 `main`；后续若发布包含 `deploy/` 的新标签，也可
改为检出该标签。

数据卷保留；`Caddyfile.generated` 和证书卷保留。升级后建议重跑一次健康检查。

### 重置工作区（谨慎，会删除用户文件）

```bash
cd /path/to/redforge/deploy
docker compose down
docker volume rm redforge-pilot_redforge_workspace
docker compose up -d
```

下次启动会从镜像里的默认 `examples/` 重新填充空卷。

## 安全清单

- [ ] 只放行 80/443（方案 A）或只让现有反代访问 `127.0.0.1:7878`（方案 B）；不要
      把 7878 映射到公网。
- [ ] 开启 HTTPS 与 Basic Auth/Cloudflare Access 等登录保护，使用强密码。
- [ ] 试点仅发给受邀朋友，不公开注册链接。
- [ ] 定期备份 `redforge_workspace` 卷；工作区只用于试点项目，不放敏感文件。
- [ ] 保留 Compose 的 `mem_limit: 2g` / `cpus: 2.0` 限制；如果 VPS 更小可下调，
      但物理构建会变慢。
- [ ] 定期执行 `docker compose logs` 检查异常访问；更新镜像时重新构建。
- [ ] 这是单共享工作区的试点部署，不是多租户服务；不要在同一个实例里放互相
      不信任的用户。

## 故障排查

| 现象 | 排查 |
| --- | --- |
| 证书签发失败 / HTTPS 打不开 | 确认 DNS A/AAAA 指向本机；放行 80/443；Cloudflare 先关代理；`docker compose logs caddy` |
| `setup.sh` 报端口占用 | 80/443 被现有网站占用，改用方案 B；不要让方案 A 抢占现有 Nginx/Caddy |
| 502 Bad Gateway | `redforge` 容器还没启动完，等几秒；`docker compose logs redforge`；确认没有改错 Caddyfile |
| 403 / 一直弹登录框 | 确认用户名密码；改密码需重跑 `setup.sh`（方案 A）或更新 htpasswd（方案 B） |
| 页面能开但保存/导出失败 | 工作区卷权限或磁盘满；检查 `docker compose logs redforge` 与 `df -h`；必要时按上文重置工作区 |
| 构建超时/很慢 | 首次构建 Rust 正常运行需几分钟；物理布线可能几十秒，反代超时保持 ≥180 秒 |
| 忘记生成密码 | 重跑 `sudo ./setup.sh --domain ... --user ...` 设置新密码；密码不会明文落盘 |

## 文件说明

| 文件 | 作用 |
| --- | --- |
| [`Dockerfile`](Dockerfile) | 多阶段构建 RedForge CLI/Studio 镜像（非 root 运行） |
| [`docker-compose.yml`](docker-compose.yml) | 方案 A：`redforge` + Caddy（共享网络命名空间） |
| [`docker-compose.behind-proxy.yml`](docker-compose.behind-proxy.yml) | 方案 B：仅 Studio，host 网络绑定宿主回环 |
| [`setup.sh`](setup.sh) | 方案 A 一键部署脚本（哈希密码、生成并校验 Caddyfile、启动、健康检查） |
| [`Caddyfile.example`](Caddyfile.example) | 方案 A Caddyfile 样例/手工配置参考 |
| [`nginx-redforge.conf.example`](nginx-redforge.conf.example) | 方案 B Nginx 反代 vhost 样例 |
| [`Caddyfile.behind-proxy.example`](Caddyfile.behind-proxy.example) | 方案 B 现有 Caddy 站点块样例 |
