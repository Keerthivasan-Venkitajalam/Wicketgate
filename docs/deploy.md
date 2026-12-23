# Putting Wicketgate in front of a site

```
visitor → nginx or Caddy (TLS) → Wicketgate :8080 → your site :3000
```

Wicketgate does not do TLS. Keep the proxy you have for that.

## nginx

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;
    proxy_buffering off;
    client_max_body_size 0;
}
```

`$connection_upgrade` needs this in the `http` block:

```nginx
map $http_upgrade $connection_upgrade { default upgrade; "" close; }
```

## Caddy

```caddy
git.example.org {
    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1
    }
}
```

## Who is the visitor?

Wicketgate believes `X-Forwarded-For` only from the addresses in `trusted_proxies` (this computer by default). If your proxy runs elsewhere, for example in another container, add its network. Behind a CDN, add the CDN's ranges as well, or every visitor seems to come from the CDN.

To check: open the site, then look at *Latest decisions* on the dashboard. If every line says *first visit* although you keep browsing under load, the address or the cookie is not arriving.

## The dashboard

It listens on `127.0.0.1:9180` and has no password. From another computer:

```sh
ssh -L 9180:127.0.0.1:9180 your-server
```

`/metrics` on the same port is in Prometheus format, `/api/state` is JSON.

## Choosing `capacity`

Start with the number of CPU cores the site may use. If the dashboard says the site is busy while the server is idle, raise it. If answers are slow although the gate is protecting, lower it.

## After a restart

Without `key_file`, a restart makes everybody a stranger again. That matters only while the site is under load. The systemd unit keeps state in `/var/lib/wicketgate`, so `key_file = "/var/lib/wicketgate/key"` works there.

Learned costs are not stored. They come back within minutes, sooner if the site is not crowded at that moment.
