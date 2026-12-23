# Security policy

Fixes go into the latest release only.

Please report vulnerabilities **privately**: open the repository's **Security** tab and choose **Report a vulnerability**. Say what you found, how to reproduce it and which version you used.

In scope, for example:

- request smuggling, or a header a visitor can use to pretend to be someone else
- forging or sharing passes
- making Wicketgate use unbounded memory or CPU time
- reaching the dashboard from outside, or running script in it
- making Wicketgate fetch an address of an attacker's choice

Not a vulnerability: a crawler that waits like a person gets pages like a person. That is [by design](README.md#what-it-does-not-do).

The dashboard has no password. Do not expose port 9180.
