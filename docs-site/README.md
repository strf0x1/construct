# construct docs site

Zensical source for the documentation served at
<https://construct.sprawlcommons.com/docs/>. The Cloudflare Worker serves the
repository's `site/` directory as static assets, so the build output is copied
to `site/docs/` and every internal link is generated relative to that path.

## Commands

Build the docs into `site/docs/`:

```sh
scripts/build-docs.sh
```

Deploy the Worker with the freshly built assets:

```sh
wrangler deploy
```

The site URL is `https://construct.sprawlcommons.com/docs/`. The landing page
at `/` is a separate file (`site/index.html`) and is not touched by the build.