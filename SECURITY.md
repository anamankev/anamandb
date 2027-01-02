# Security

Please don't post the details of a security problem in a public issue.

Use **Report a vulnerability** on the [Security tab](https://github.com/anamankev/anamandb/security). If you don't see it, open an issue that says only that you found a security problem, and you'll get a private way to send the details.

Include the version (`hopdb --version`), what you did, and what happened. Fixes go into the newest version.

## What to expect from hopdb

- Without a token it only listens on your own machine, and it refuses requests meant for another host.
- `HOPDB_TOKEN` allows everything. `HOPDB_READ_TOKEN` can only read.
- Agents can only read unless you start hopdb with `--allow-writes`.
- There is no TLS. Put a proxy in front before you open it to a network.
- Files are not encrypted.
