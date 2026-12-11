// Linux end-to-end qualification against an installed distribution.
// Run with FERRITE, PLAYWRIGHT_MODULE and CHROME set to absolute paths.
import assert from 'node:assert/strict'
import {execFile, execFileSync, spawn} from 'node:child_process'
import {once} from 'node:events'
import {chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, watch, writeFileSync} from 'node:fs'
import {createInterface} from 'node:readline'
import {connect} from 'node:net'
import {tmpdir} from 'node:os'
import {dirname, join} from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'
import {promisify} from 'node:util'

const {chromium} = await import(process.env.PLAYWRIGHT_MODULE)
const ferrite = process.env.FERRITE
const scratch = mkdtempSync(join(tmpdir(), 'ferrite-qual-'))
const state = join(scratch, 'state')
const env = {HOME: scratch, PATH: '/usr/bin:/bin', FERRITE_PROJECTION_STATE: state}
const exec = promisify(execFile)
const run = async (...args) => JSON.parse((await exec(ferrite, args, {
  env, cwd: scratch, timeout: 55_000, maxBuffer: 5 * 1024 * 1024,
})).stdout)
const projections = (...args) => run('projections', ...args)
const report = (q, data) => console.log(JSON.stringify({q, ...data}))
const recordedMcp = []
const openClients = new Set()
let browser
let unrelated

function fixture(name) {
  const root = join(scratch, name)
  const manifests = join(root, '.github/projections')
  mkdirSync(manifests, {recursive: true})
  const file = join(root, 'fixture.txt')
  writeFileSync(file, 'first')
  writeFileSync(join(manifests, 'fixture.json'), JSON.stringify({
    id: 'fixture', title: 'Ferrite fixture', renderer: 'graph', relevance: ['fixture.txt'],
    extractor: {access: 'files', command: ['python3', 'extract.py'], sources: ['extract.py']},
  }))
  writeFileSync(join(root, 'extract.py'), `import os, time
from pathlib import Path
from projections import request, result
root = Path(request.root)
value = (root / 'fixture.txt').read_text()
if value == 'fail':
    raise SystemExit('intentional extraction failure')
if value == 'slow':
    time.sleep(0.5)
if value == 'crash':
    (root / 'owned.pid').write_text(str(os.getpid()))
    time.sleep(30)
result(entities={value: {"kind": "fixture", "label": value}})
`)
  for (const args of [['init', '-q'], ['add', '.'], ['-c', 'user.name=Qualification', '-c',
    'user.email=qualification@example.invalid', 'commit', '-qm', 'fixture']]) {
    execFileSync('/usr/bin/git', args, {cwd: root, env, timeout: 3000})
  }
  return {root, file}
}

async function client() {
  const process = spawn(ferrite, ['--mcp'], {env, cwd: scratch, stdio: ['pipe', 'pipe', 'pipe']})
  openClients.add(process)
  const exit = once(process, 'exit')
  const messages = createInterface({input: process.stdout})[Symbol.asyncIterator]()
  let id = 0
  async function rpc(method, params) {
    process.stdin.write(JSON.stringify({jsonrpc: '2.0', id: ++id, method, params}) + '\n')
    let timer
    try {
      const response = await Promise.race([messages.next(), new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`Timed out: ${method}`)), 50_000)
      })])
      assert.equal(response.done, false)
      const value = JSON.parse(response.value)
      assert.equal(value.jsonrpc, '2.0')
      assert.equal(value.id, id)
      assert.equal(value.error, undefined, JSON.stringify(value.error))
      recordedMcp.push(method)
      return value.result
    } finally { clearTimeout(timer) }
  }
  await rpc('initialize', {protocolVersion: '2024-11-05', capabilities: {},
    clientInfo: {name: 'pass01-qualification', version: '1'}})
  process.stdin.write(JSON.stringify({jsonrpc: '2.0', method: 'notifications/initialized'}) + '\n')
  return {
    rpc,
    async tool(name, args = {}, isError = false) {
      const result = await rpc('tools/call', {name: `projection_${name}`, arguments: args})
      assert.equal(result.isError, isError, JSON.stringify(result))
      if (isError) return result.content[0].text
      assert.deepEqual(JSON.parse(result.content[0].text), result.structuredContent)
      return result.structuredContent.projection
    },
    async close() {
      process.stdin.end()
      const [code] = await exit
      openClients.delete(process)
      assert.equal(code, 0)
    },
  }
}

function live(pid) {
  try {
    return !readFileSync(`/proc/${pid}/stat`, 'utf8').split(') ').at(-1).startsWith('Z ')
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
    return false
  }
}

async function until(condition, ms = 5000) {
  const deadline = performance.now() + ms
  while (!condition()) {
    assert(performance.now() < deadline, 'Condition did not become true')
    await delay(20)
  }
}

function registryGeneration(id, generation) {
  return JSON.parse(readFileSync(join(state, 'registry.json'), 'utf8'))[id]?.generation === generation
}

try {
  assert(!existsSync('/usr/bin/projections') && !existsSync('/bin/projections'))
  const cold = performance.now()
  const starters = await Promise.all(Array.from({length: 12}, () => run('runtime', 'start')))
  const withoutViewer = starters[0].pid
  assert.equal(new Set(starters.map(status => status.pid)).size, 1)
  report('Q02', {clients: starters.length, pid: withoutViewer, concurrent_start_ms: performance.now() - cold})
  const startWarm = performance.now()
  assert.equal((await run('runtime', 'status')).pid, withoutViewer)
  report('resources', {warm_cli_ms: performance.now() - startWarm})

  const a = fixture('alpha')
  const b = fixture('beta')
  const first = await client()
  const listed = await first.rpc('tools/list')
  assert(listed.tools.some(tool => tool.name === 'tool_define'))
  assert.equal(listed.tools.filter(tool => tool.name.startsWith('projection_')).length, 7)
  const [{id}] = await first.tool('register', {root: a.root, manifest: 'fixture'})
  assert.match(await first.tool('refresh', {id}, true), /authorize/i)
  await projections('register', a.root, 'fixture', '--authorize')
  const initial = await first.tool('refresh', {id})
  assert.equal(initial.status, 'ready', JSON.stringify(initial))
  assert.equal(initial.generation, 1)
  const shown = await first.tool('show', {id})
  await first.close()
  const second = await client()
  const obtained = await second.tool('get', {id})
  assert.equal(obtained.id, id)
  assert.equal(obtained.generation, initial.generation)
  assert.equal((await second.tool('show', {id})).url, shown.url)
  assert.equal((await run('runtime', 'status')).pid, withoutViewer)
  report('Q03', {id, generation: obtained.generation, same_url: true})

  const [{id: other}] = await projections('register', b.root, 'fixture', '--authorize')
  assert.notEqual(id, other)
  assert.equal((await second.tool('get', {id: other})).generation, 0)
  assert.equal((await second.tool('refresh', {id: other})).generation, 1)
  assert.equal((await projections('get', other)).generation, 1)
  const otherView = await projections('show', other)
  assert.notEqual(otherView.url, shown.url)

  browser = await chromium.launch({executablePath: process.env.CHROME, headless: true,
    args: ['--disable-background-networking'], timeout: 15_000})
  const context = await browser.newContext()
  const origin = new URL(shown.url).origin
  const blocked = []
  await context.route('**/*', route => {
    if (new URL(route.request().url()).origin === origin) return route.continue()
    blocked.push(new URL(route.request().url()).origin)
    return route.abort()
  })
  const page = await context.newPage()
  const rendered = value => page.frameLocator('iframe[sandbox="allow-scripts"]').first()
    .locator(`[data-entity-id="${value}"]`)
  await page.goto(otherView.url, {timeout: 12_000})
  await rendered('first').waitFor({state: 'visible', timeout: 12_000})
  report('Q04', {id: other, generation: 1, renderer_entity: 'first'})

  await page.goto(shown.url, {timeout: 12_000})
  await rendered('first').waitFor({state: 'visible', timeout: 12_000})
  let navigations = 0
  page.on('framenavigated', frame => { if (frame === page.mainFrame()) navigations++ })
  writeFileSync(a.file, 'second')
  let publication
  const watcher = watch(state, () => {
    if (publication === undefined && registryGeneration(id, 2)) publication = performance.now()
  })
  try {
    const refreshing = second.tool('refresh', {id})
    await rendered('second').waitFor({state: 'visible', timeout: 12_000})
    const painted = performance.now()
    assert.equal((await refreshing).generation, 2)
    assert.equal(navigations, 0)
    assert.equal(page.url(), shown.url)
    assert.equal((await projections('get', id)).generation, 2)
    assert.equal(await rendered('first').count(), 0)
    const isolated = await projections('get', other)
    assert.equal(isolated.generation, 1)
    assert.match(JSON.stringify(isolated.graph), /"first"/)
    assert.doesNotMatch(JSON.stringify(isolated.graph), /"second"/)
    report('Q10', {first: id, second: other, same_manifest_id: 'fixture', independent_generations: [2, 1]})
    report('Q05', {generation: 2, publication_to_observed_dom_ms: publication === undefined ? null : painted - publication, main_frame_navigations: navigations})
  } finally { watcher.close() }

  writeFileSync(a.file, 'fail')
  const failed = await second.tool('refresh', {id})
  assert.equal(failed.status, 'failed')
  assert.match(failed.diagnostic, /intentional extraction failure/)
  const retained = await second.tool('get', {id})
  assert.equal(retained.generation, 2)
  assert.match(JSON.stringify(retained.graph), /"second"/)
  await rendered('second').waitFor({state: 'visible', timeout: 3000})
  report('Q06', {retained_generation: retained.generation, diagnostic: failed.diagnostic})

  writeFileSync(a.file, 'slow')
  const concurrent = performance.now()
  const results = await Promise.all([projections('refresh', id), projections('refresh', id)])
  assert.deepEqual(results.map(result => result.generation).sort(), [3, 4])
  report('Q07', {requests: 2, generations: [3, 4], wall_ms: performance.now() - concurrent})

  const response = await page.request.post(new URL('control/stop', shown.url).href, {timeout: 3000})
  assert.equal(response.status(), 403)
  assert.equal((await page.request.get(origin + '/control/state', {timeout: 3000})).status(), 404)
  assert.equal((await page.request.post(new URL('view/report', shown.url).href, {
    headers: {Origin: 'https://example.invalid'}, data: {}, timeout: 3000,
  })).status(), 403)
  assert.equal((await page.request.get(new URL('view/state?viewer=unallocated', shown.url).href, {timeout: 3000})).status(), 400)
  assert.equal(statSync(state).mode & 0o777, 0o700)
  assert.equal(statSync(join(state, 'runtime.sock')).mode & 0o777, 0o600)
  const protocolError = await new Promise((resolve, reject) => {
    const socket = connect(join(state, 'runtime.sock'))
    let data = ''
    socket.setTimeout(3000, () => socket.destroy(Error('protocol timeout')))
    socket.on('error', reject).on('data', chunk => {data += chunk}).on('end', () => resolve(JSON.parse(data)))
    socket.write('{"version":999,"operation":"status","id":null}\n')
  })
  assert.match(protocolError.result.Err, /Incompatible/)
  report('Q14', {bind: origin, control: 403, untokened: 404, foreign_origin: 403, sandbox: 'allow-scripts', ipc_mode: '0600', version_rejection: true})
  assert.equal(blocked.length, 0)
  report('Q11', {distribution: dirname(ferrite), standalone_cli_on_path: false, external_browser_requests: blocked.length})
  await second.close()

  unrelated = spawn('/usr/bin/sleep', ['120'], {env, cwd: scratch, stdio: 'ignore'})
  const procId = withoutViewer
  const viewerChildren = readFileSync(`/proc/${procId}/task/${procId}/children`, 'utf8').trim().split(/\s+/).map(Number)
  assert(viewerChildren.some(live))
  const cpu = () => viewerChildren.concat(procId).map(pid => {
    const stat = readFileSync(`/proc/${pid}/stat`, 'utf8').split(') ').at(-1).split(' ')
    return Number(stat[11]) + Number(stat[12])
  }).reduce((sum, ticks) => sum + ticks, 0)
  await browser.close()
  browser = undefined
  const ticks = cpu()
  await delay(1000)
  const idle = cpu() - ticks
  const rss = pid => Number(readFileSync(`/proc/${pid}/status`, 'utf8').match(/^VmRSS:\s+(\d+) kB/m)?.[1])
  report('resources', {idle_cpu_ticks_1s: idle, runtime_rss_kib: rss(procId), viewer_rss_kib: viewerChildren.reduce((sum, pid) => sum + rss(pid), 0)})
  await run('runtime', 'stop')
  await until(() => !live(procId) && viewerChildren.every(pid => !live(pid)))
  assert(!existsSync(join(state, 'runtime.sock')))
  assert(live(unrelated.pid))
  report('Q13', {owned_viewer_children: viewerChildren.length, unrelated_alive: true, endpoint_removed: true})

  const coldAgain = performance.now()
  const restarted = await run('runtime', 'start')
  report('resources', {cold_cli_ms: performance.now() - coldAgain})
  assert.notEqual(restarted.pid, procId)
  assert.equal((await projections('get', id)).generation, 4)
  assert.equal((await projections('get', other)).generation, 1)
  report('Q08', {recovered: [id, other], generations: [4, 1]})

  writeFileSync(a.file, 'crash')
  const aborted = projections('refresh', id).then(() => null, error => error)
  const marker = join(a.root, 'owned.pid')
  await until(() => existsSync(marker) && readFileSync(marker, 'utf8').length > 0)
  const owned = Number(readFileSync(marker, 'utf8'))
  assert(live(owned))
  process.kill(restarted.pid, 'SIGKILL')
  assert(await aborted)
  const recovery = performance.now()
  const recovered = await run('runtime', 'start')
  assert.notEqual(recovered.pid, restarted.pid)
  await until(() => !live(owned))
  const stale = await projections('get', id)
  assert.equal(stale.status, 'stale')
  assert.equal(stale.generation, 4)
  report('Q09', {owned_extractor_drained: true, startup_and_cleanup_ms: performance.now() - recovery, retained_generation: 4})
  assert.equal((await projections('remove', other)).removed, true)
  assert.equal((await projections('list')).length, 1)
  await run('runtime', 'stop')
  assert.equal((await run('runtime', 'status')).running, false)
  const startupClient = await client()
  assert.equal((await startupClient.tool('list')).length, 1)
  await startupClient.close()
  assert.equal((await run('runtime', 'status')).running, true)
  report('Q15', {framed_messages: recordedMcp.length, mcp_started_runtime: true, projection_failures_included: true})
} finally {
  for (const client of openClients) client.kill()
  if (browser) await browser.close()
  if (unrelated) unrelated.kill()
  await run('runtime', 'stop').catch(() => {})
  chmodSync(scratch, 0o700)
  rmSync(scratch, {recursive: true, force: true})
}
