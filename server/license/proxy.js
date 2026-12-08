// The licence server's other name (mosaik): every request goes, as it came, to the Worker that
// has always run the server (omnichat-license) through a service binding. Its data, secrets and
// cron stay there; it sees this name in the request's address and uses it in the links it makes
// (ORIGINS in its config). tools/deploy-server.sh deploys both.
export default {
  fetch(req, env) {
    return env.SERVER.fetch(req)
  },
}
