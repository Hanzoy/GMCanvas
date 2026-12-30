// dsh owns authorization, the loopback callback and all credential writes.
// The only output to GMCanvas is the browser URL for this attempt.
export default async function login(ctx) {
  const account = ctx.deepseekAccount
  const client = {
    version: process.env.GMC_VERSION,
    locale: 'zh_CN',
    timezoneOffsetSeconds: -new Date().getTimezoneOffset() * 60,
  }
  try {
    const { attempt } = await account.startSignIn(client, ctx.webServer.getOrigin(), 'web')
    // Closing the GMCanvas login job closes this pipe even on Windows.
    const controller = new AbortController()
    process.stdin.once('end', () => controller.abort()).resume()
    let opened = false
    for await (const { state } of account.watch(controller.signal)) {
      const current = state.attempt
      if (current?.id !== attempt.id) break
      if (current.phase === 'waiting-browser' && !opened) {
        opened = true
        process.stdout.write(current.authorizeUrl + '\n')
      }
      if (current.phase === 'succeeded') {
        // Allow the official callback handler to flush the completion redirect.
        setImmediate(() => process.exit(0))
        return
      }
      if (['cancelled', 'failed', 'expired'].includes(current.phase)) break
    }
    if (controller.signal.aborted) await account.cancelSignIn(attempt.id)
  } catch {
    // Never forward authorization errors or callback parameters to the host.
  }
  setImmediate(() => process.exit(1))
}
