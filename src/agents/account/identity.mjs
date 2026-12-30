// Balance services are optional. A slow or unavailable wallet must not mask sign-in.
const deadline = 4000
function bounded(query) {
  return Promise.race([
    query.catch(() => undefined),
    new Promise(resolve => setTimeout(resolve, deadline)),
  ])
}

async function accountBalance(account, client) {
  const wallets = await account.getBalance(client)
  if (wallets?.status !== 'ready') return
  const amounts = new Map()
  // Harness reports separate recharge and bonus wallets, possibly in different currencies.
  for (const [field, list] of [['paid', wallets.value], ['bonus', wallets.bonusWallets]]) {
    for (const {currency, balance} of list ?? []) {
      if (!['CNY', 'USD'].includes(currency) || !balance?.trim()) return
      const amount = Number(balance)
      if (!Number.isFinite(amount)) return
      const row = amounts.get(currency) ?? { currency, remaining: 0 }
      row[field] = (row[field] ?? 0) + amount
      row.remaining += amount
      if (!Number.isFinite(row.remaining)) return
      amounts.set(currency, row)
    }
  }
  if (amounts.size) return [...amounts.values()]
}

async function apiKeyInfo(ctx, result) {
  const auth = ctx.get?.('deepseekAuth')
  const request = {
    consumer: 'gmcanvas-account', accepts: ['api-key'], billing: 'api-key',
    destination: { path: '/user/balance' },
  }
  const source = auth?.routeKind?.('deepseek-official') === 'api-key'
    ? auth.candidates(request)[0] : undefined
  const configured = source
    ? await source.configured()
    : (await ctx.credentials.describe('DEEPSEEK_API_KEY')).configured
  result.has_key = configured === true
  if (!result.has_key) return

  const url = 'https://api.deepseek.com/user/balance'
  if (source?.endpoint !== url) {
    result.key_balance = [] // A relay key must never be sent to DeepSeek.
    return
  }
  const signal = AbortSignal.timeout(deadline)
  const grant = await auth.authorize({ ...request, destination: { url } }, signal)
  if (grant?.endpoint !== url || grant.kind !== 'api-key') return
  const response = await fetch(url, { headers: grant.headers, redirect: 'error', signal })
  if (!response.ok) return
  const { balance_infos } = await response.json()
  if (Array.isArray(balance_infos) && balance_infos.length) {
    result.key_balance = balance_infos.map(({currency, total_balance, topped_up_balance, granted_balance}) =>
      ({currency, total_balance, topped_up_balance, granted_balance}))
  }
}

// This short-lived dsh process exports display fields only. The grant stays in dsh.
export default async function accountInfo(ctx) {
  const result = { has_key: false }
  const key = bounded(apiKeyInfo(ctx, result))
  const state = await ctx.deepseekAccount.getState().catch(() => null)
  if (state?.status === 'signed-out') {
    result.signed_in = false
  } else if (state?.status === 'credential-stored') {
    const client = {
      version: process.env.GMC_VERSION,
      locale: 'zh_CN',
      timezoneOffsetSeconds: -new Date().getTimezoneOffset() * 60,
    }
    const [profile, balance] = await Promise.all([
      ctx.deepseekAccount.getProfile(client).catch(() => null),
      bounded(accountBalance(ctx.deepseekAccount, client)),
    ])
    if (profile?.status === 'ready') {
      result.signed_in = true
      result.user_id = profile.value.id
      result.name = profile.value.name?.trim() || null
      result.contact = profile.value.contact?.trim() || null
      result.avatar_url = profile.value.avatarUrl
      result.balance = balance
    }
  }
  await key
  process.stdout.write(JSON.stringify(result) + '\n', () => process.exit(0))
}
