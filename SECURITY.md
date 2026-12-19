# Security

Please report a security problem in private: on GitHub open **Security**, then **Report a vulnerability**.
Do not open a public issue for it.

**Never post passwords, session ids, your `state/` folder or a full log**, neither in an issue nor in a report.
If a password got out, change it in the game first.

What matters most here:

- Passwords belong in the keyring of the system and nowhere else.
- The page listens only on `127.0.0.1` and answers only with the key of the current start.
- Nothing but the game servers and the login of Playa Games is contacted.

Only the latest release gets fixes.
