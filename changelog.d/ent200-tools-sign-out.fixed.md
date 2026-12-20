- **Sign out in the tools app stays signed out** (enterprise#200). On a server that reads nothing
  without credentials, Sign out of a single sign-on session loaded the page again, which went
  through the sign-in, and a provider that still knew the browser signed it straight back in. The
  tools now show a **You are signed out** page with **Sign in** (back to the page signed out
  from); `/~/config.json` says whether the server reads anonymously (`anonymous`), and
  `/~/?signed-out` answers without sending the browser to sign in. With anonymous reading, Sign
  out loads the page again, as before.
