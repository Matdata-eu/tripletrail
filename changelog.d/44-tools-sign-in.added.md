- The tools app at `/~/` signs in with an API key (#44). It reads anonymously where the server
  allows it; **Sign in**, or a request refused for want of credentials, asks for a key, which
  is kept in the browser tab only and sent only to this server. Without credentials, the app's
  page and files load (they hold no data), so a browser can sign in on a server that reads
  nothing anonymously.
