# Local administrator setup and player passwords

Open SatisHost's **Server** page and start the selected dedicated server from the app. Once the local process is detected, choose **Check server setup**. This read-only check matches the HTTPS endpoint to the local process that SatisHost started and checks the game's initial-administrator challenge; it does not claim the server, change a password, or send a password.

- For **Set up a new server**, enter a name, choose and repeat a new administrator password (at least eight characters), and select **Set password and connect**.
- For **Sign in to this server**, enter the existing Satisfactory dedicated-server administrator password. It is not your Steam account password or your player join password. Signing in cannot claim the server or change its administrator password. If the old password is unknown, this UI has no reset or bypass.
- If the check cannot establish the setup state, try again once the game's startup or map load has finished. A changed certificate must be reviewed before sending credentials.
- A manually launched server does not use the local claim helper. Its existing trusted certificate and application token can still be configured through **Settings → Connection**.

After connecting, **Settings → Connection → Player join password** is for the separate password players use in Satisfactory to join. Choose **Manage join password**, enter the existing administrator password, and then choose and review a new player password. Removing it is a separate action with a warning and confirmation; it allows anyone with network access to join without a player password.

SatisHost sends passwords only to the exact, certificate-pinned local server. It does not save them. Ordinary operation uses the separate application token; successful local setup saves it protected by Windows, if available. Player-password changes use the shipped game's `SetClientPassword` API and may invalidate existing player sign-ins. No feature resets or rotates an already set administrator password here.
