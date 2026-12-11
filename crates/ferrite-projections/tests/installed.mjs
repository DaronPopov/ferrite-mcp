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
if value == 'slow-long':
    (root / 'active.marker').touch()
    time.sleep(2.5)
if value.startswith('graph:'):
    entity = value.removeprefix('graph:')
    result(entities={entity: {'kind': 'fixture', 'label': entity}, 'anchor': {'kind': 'fixture', 'label': 'anchor'}},
           relationships=[{'id': 'edge', 'kind': 'links', 'from': 'anchor', 'to': entity}])
    raise SystemExit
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
  for (const name of ['register', 'list', 'get', 'refresh', 'show', 'status', 'remove']) {
    assert(listed.tools.some(tool => tool.name === `projection_${name}`))
  }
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
  assert.deepEqual(results.map(result => result.generation).sort(), [3, 3])
  report('Q07', {requests: 2, generations: [3, 3], wall_ms: performance.now() - concurrent})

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
  assert.equal((await projections('get', id)).generation, 3)
  assert.equal((await projections('get', other)).generation, 1)
  report('Q08', {recovered: [id, other], generations: [3, 1]})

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
  assert.equal(stale.generation, 3)
  report('Q09', {owned_extractor_drained: true, startup_and_cleanup_ms: performance.now() - recovery, retained_generation: 3})
  assert.equal((await projections('remove', other)).removed, true)
  assert.equal((await projections('list')).length, 1)
  await run('runtime', 'stop')
  assert.equal((await run('runtime', 'status')).running, false)
  const startupClient = await client()
  assert.equal((await startupClient.tool('list')).length, 1)
  await startupClient.close()
  assert.equal((await run('runtime', 'status')).running, true)
  report('Q15', {framed_messages: recordedMcp.length, mcp_started_runtime: true, projection_failures_included: true})
  const reactive = fixture('reactive')
  writeFileSync(reactive.file, 'graph:alpha')
  const [{id: watched}] = await projections('register', reactive.root, 'fixture', '--authorize')
  await projections('refresh', watched)
  await projections('watch', watched)
  const snapshot = async () => projections('status', watched)
  async function waitForState(predicate, ms = 6500) {
    const end = performance.now() + ms
    for (;;) {
      const state = await snapshot()
      if (predicate(state)) return state
      assert(performance.now() < end, JSON.stringify(state))
      await delay(15)
    }
  }
  const query = spec => projections('query', watched, JSON.stringify(spec))
  assert.equal((await query({action: 'entity', entity: 'alpha'})).result.items[0].id, 'alpha')
  assert.equal((await query({action: 'outgoing', entity: 'anchor'})).result.items[0].to, 'alpha')
  assert.equal((await query({action: 'incoming', entity: 'alpha'})).result.items[0].from, 'anchor')
  assert.deepEqual((await query({action: 'path', from: 'anchor', to: 'alpha', depth: 2})).result.path, ['anchor', 'alpha'])
  assert.equal((await query({action: 'neighborhood', entity: 'alpha', depth: 1})).result.items.length, 2)
  report('R11', {entity: 'alpha', edge: 'anchor → alpha', neighborhood: 2})
  const warmStatus = []
  for (let index = 0; index < 105; index++) {
    const start = performance.now()
    await run('runtime', 'status')
    if (index >= 5) warmStatus.push(performance.now() - start)
  }
  warmStatus.sort((left, right) => left - right)
  report('P01', {samples: warmStatus.length, median_ms: warmStatus[49], p95_ms: warmStatus[94], max_ms: warmStatus[99]})
  const beforeUnrelated = await snapshot()
  writeFileSync(join(reactive.root, 'unrelated.txt'), 'ignore')
  await delay(450)
  assert.equal((await snapshot()).attempts, beforeUnrelated.attempts)
  report('R04', {attempts: beforeUnrelated.attempts})

  const viewer = await projections('show', watched)
  browser = await chromium.launch({executablePath: process.env.CHROME, headless: true, timeout: 15000})
  const reactivePage = await browser.newPage()
  await reactivePage.goto(viewer.url, {timeout: 12000})
  const visible = id => reactivePage.frameLocator('iframe[sandbox="allow-scripts"]').first().locator(`[data-entity-id="${id}"]`)
  await visible('alpha').waitFor({state: 'visible', timeout: 12000})

  writeFileSync(reactive.file, 'slow-long')
  await until(() => existsSync(join(reactive.root, 'active.marker')))
  const slow = await snapshot()
  assert.equal(slow.status, 'extracting')
  const samples = []
  for (let index = 0; index < 100; index++) {
    const t = performance.now()
    assert.equal((await query({action: 'entity', entity: 'alpha'})).generation, 1)
    samples.push(performance.now() - t)
  }
  const annotation = await projections('canvas-edit', watched, '0', JSON.stringify({
    action: 'annotate', entity: 'alpha', author: 'qualification', kind: 'proposed_optimization', text: 'Review alpha.',
  }))
  assert.equal(annotation.canvas.revision, 1)
  assert.equal((await snapshot()).status, 'extracting')
  samples.sort((a, b) => a - b)
  report('R02', {samples: samples.length, median_ms: samples[49], p95_ms: samples[94], max_ms: samples[99], canvas_revision: 1})
  await reactivePage.getByLabel('Canvas annotations').getByText('qualification: Review alpha.').waitFor({state: 'visible', timeout: 5000})
  const canvasClient = await client()
  const canvasBefore = await canvasClient.tool('canvas_state', {id: watched})
  const attemptsBefore = (await snapshot()).attempts
  const beforeFocus = performance.now()
  const focused = await canvasClient.tool('canvas_edit', {id: watched, revision: canvasBefore.canvas.revision,
    edit: {action: 'select', entities: ['anchor'], focus: 'anchor'}})
  const selection = reactivePage.frameLocator('iframe[sandbox="allow-scripts"]').first()
  await selection.locator('[data-entity-id="anchor"].selected').waitFor({state: 'visible', timeout: 7000})
  const focusMs = performance.now() - beforeFocus
  const settledReport = reactivePage.waitForResponse(response => {
    if (!new URL(response.url()).pathname.endsWith('/view/report') || response.status() !== 200) return false
    const data = response.request().postDataJSON()
    return data?.selection === 'anchor' && data?.generation >= 0
  }, {timeout: 5000})
  const updated = await canvasClient.tool('canvas_edit', {id: watched, revision: focused.canvas.revision,
    edit: {action: 'annotate', annotation: 1, entity: 'alpha', author: 'qualification', kind: 'proposed_optimization', text: 'Reviewed alpha.'}})
  await reactivePage.getByLabel('Canvas annotations').getByText('qualification: Reviewed alpha.').waitFor({state: 'visible', timeout: 5000})
  assert.equal((await snapshot()).attempts, attemptsBefore)
  report('R13', {annotation_visible: true, focus_round_trip_ms: focusMs, revision: updated.canvas.revision})
  await settledReport
  const userReports = []
  reactivePage.on('request', request => {
    if (!new URL(request.url()).pathname.endsWith('/view/report')) return
    const data = request.postDataJSON()
    userReports.push({selection: data?.selection, generation: data?.generation})
  })
  const selectionStarted = performance.now()
  await visible('alpha').press('Enter', {timeout: 7000})
  await selection.locator('[data-entity-id="alpha"].selected').waitFor({state: 'visible', timeout: 5000})
  let selected
  const selectionDeadline = performance.now() + 3000
  do {
    selected = await canvasClient.tool('canvas_state', {id: watched})
    if (selected.canvas.focus === 'alpha') break
    await delay(25)
  } while (performance.now() < selectionDeadline)
  assert.equal(selected.canvas.focus, 'alpha', JSON.stringify(userReports))
  report('R12', {entity: selected.canvas.focus, canvas_revision: selected.canvas.revision, propagation_ms: performance.now() - selectionStarted})
  const rejected = await canvasClient.tool('canvas_edit', {id: watched, revision: updated.canvas.revision,
    edit: {action: 'select', entities: [], focus: null}}, true)
  assert.match(rejected, /revision conflict/)
  await canvasClient.close()
  const reconnect = await client()
  assert.deepEqual(await reconnect.tool('canvas_state', {id: watched}), selected)
  await reconnect.close()
  report('R14', {canvas_revision: selected.canvas.revision, generation: selected.generation})
  const rejoined = await browser.newPage()
  await rejoined.goto(viewer.url, {timeout: 12000})
  await rejoined.getByLabel('Canvas annotations').getByText('qualification: Reviewed alpha.').waitFor({state: 'visible', timeout: 12000})
  await rejoined.close()
  report('R17', {same_named_url: true, recovered_annotation: true})


  // If the slow attempt finished while the browser was opening, start another controlled active mutation.
  const current = await snapshot()
  if (current.status !== 'extracting') {
    rmSync(join(reactive.root, 'active.marker'))
    writeFileSync(reactive.file, 'slow-long')
    await until(() => existsSync(join(reactive.root, 'active.marker')))
  }
  const activeRecord = await snapshot()
  const mutations = performance.now()
  for (let index = 0; index < 100; index++) writeFileSync(reactive.file, `graph:burst${index}`)
  const final = await waitForState(state => state.status === 'ready' && state.generation > activeRecord.generation)
  await visible('burst99').waitFor({state: 'visible', timeout: 12000})
  report('R03', {generation: final.generation, source_to_visible_ms: performance.now() - mutations})
  report('R05', {writes: 100, attempts: final.attempts - activeRecord.attempts})
  assert.equal(final.generation, activeRecord.generation + 1)
  report('R06', {active_generation: activeRecord.generation, final: final.generation})
  const sameAttempt = final.attempts
  writeFileSync(reactive.file, 'graph:burst99')
  const same = await waitForState(state => state.attempts > sameAttempt && state.status === 'ready')
  assert.equal(same.generation, final.generation)
  report('R08', {generation: same.generation, attempts: same.attempts})
  const old = await projections('generation', watched, '1')
  assert.match(JSON.stringify(old.graph), /"alpha"/)
  await projections('pin', watched, '1')
  let generation = same.generation
  for (let index = 0; index < 5; index++) {
    writeFileSync(reactive.file, `graph:extra${index}`)
    generation = (await waitForState(state => state.generation > generation && state.status === 'ready')).generation
  }
  const history = await projections('history', watched)
  assert.equal(history.retained.length, 4)
  assert.equal(history.retained[0], 1)
  const delta = await projections('compare', watched, '1', String(generation))
  assert(delta.diff.entities.removed.includes('alpha'))
  assert(delta.diff.relationships.modified.includes('edge'))
  report('R10', {retained: history.retained, pinned: history.pinned})
  const previous = await projections('canvas-state', watched)
  assert.equal(previous.canvas.annotations[0].resolved, false)
  const edits = await Promise.allSettled([
    projections('canvas-edit', watched, String(previous.canvas.revision), JSON.stringify({action: 'select', entities: ['anchor'], focus: 'anchor'})),
    projections('canvas-edit', watched, String(previous.canvas.revision), JSON.stringify({action: 'select', entities: [], focus: null})),
  ])
  assert.equal(edits.filter(edit => edit.status === 'fulfilled').length, 1)
  report('R16', {accepted: 1, conflicts: 1, browser_edits_tested: false})
  const beforeTamper = await snapshot()
  const extractor = join(reactive.root, 'extract.py')
  writeFileSync(extractor, readFileSync(extractor, 'utf8') + '\n# changed after approval\n')
  const unauthorized = await waitForState(state => state.status === 'stale' && !state.authorized)
  assert.equal(unauthorized.attempts, beforeTamper.attempts)
  report('R07', {attempts: unauthorized.attempts, authorized: unauthorized.authorized})
  let cursor = await projections('events')
  const oldest = cursor.earliest - 1
  let canvas = await projections('canvas-state', watched)
  for (let index = 0; index < 260; index++) {
    canvas = await projections('canvas-edit', watched, String(canvas.canvas.revision),
      JSON.stringify({action: 'select', entities: index % 2 ? ['anchor'] : [], focus: null}))
  }
  const gap = await projections('events', cursor.epoch, String(oldest))
  assert.equal(gap.gap, true)
  assert.equal(gap.events.length, 0)
  report('R18', {earliest: gap.earliest, latest: gap.latest})
  await run('runtime', 'stop')
  await run('runtime', 'start')
  const restored = await projections('canvas-state', watched)
  assert.equal(restored.generation, generation)
  assert.equal(restored.canvas.revision, canvas.canvas.revision)
  assert.equal((await snapshot()).watching, true)
  assert.deepEqual((await projections('history', watched)).retained, history.retained)
  report('R15', {canvas_revision: restored.canvas.revision, generation, watching: true})
  const activities = await client()
  const command = await activities.rpc('tools/call', {name: 'which', arguments: {name: 'git', private_argument: 'pass02-private-fixture'}})
  assert.equal(command.isError, false)
  const recent = await projections('events')
  const recorded = recent.events.filter(event => event.activity?.tool === 'which')
  assert.deepEqual(recorded.map(event => event.kind), ['agent_operation_started', 'agent_operation_completed'])
  assert(!JSON.stringify(recorded).includes('pass02-private-fixture'))
  await activities.close()
  report('R25_metadata', {events: recorded.length, sensitive_argument_present: false})
  if (process.env.FERRITE_QUALIFY_IDLE === '1') {
    const reopened = await projections('show', watched)
    await reactivePage.goto(reopened.url, {timeout: 12000})
    await visible('extra4').waitFor({state: 'visible', timeout: 12000})
    const status = await run('runtime', 'status')
    const ids = [status.pid, status.viewer_pid]
    const snapshotIdle = () => ids.map(pid => {
      const counters = readFileSync(`/proc/${pid}/stat`, 'utf8').split(') ').at(-1).split(' ')
      const rss = Number(readFileSync(`/proc/${pid}/status`, 'utf8').match(/^VmRSS:\s+(\d+) kB/m)?.[1])
      return {cpu: Number(counters[11]) + Number(counters[12]), rss}
    })
    await delay(1000)
    let polls = 0
    reactivePage.on('request', request => { if (new URL(request.url()).pathname.endsWith('/view/state')) polls++ })
    const start = snapshotIdle()
    const eventStart = (await projections('events')).latest
    await delay(60000)
    const stop = snapshotIdle()
    const eventEnd = (await projections('events')).latest
    assert(eventStart === eventEnd)
    assert(polls < 10)
    report('R23', {seconds: 60, polls, event_growth: eventEnd - eventStart,
      ticks: stop.map((process, index) => process.cpu - start[index].cpu),
      rss_before: start.map(process => process.rss), rss_after: stop.map(process => process.rss)})
  }


  await projections('register', reactive.root, 'fixture', '--authorize')
  rmSync(join(reactive.root, 'active.marker'), {force: true})
  writeFileSync(reactive.file, 'slow-long')
  await until(() => existsSync(join(reactive.root, 'active.marker')))
  const beforeStop = await run('runtime', 'status')
  const startedStop = performance.now()
  await run('runtime', 'stop')
  await until(() => !live(beforeStop.pid) && (!beforeStop.viewer_pid || !live(beforeStop.viewer_pid)))
  assert(!existsSync(join(state, 'runtime.sock')))
  report('R20', {stop_during_extraction_ms: performance.now() - startedStop, viewer_and_daemon_exited: true})

} finally {
  for (const client of openClients) client.kill()
  if (browser) await browser.close()
  if (unrelated) unrelated.kill()
  await run('runtime', 'stop').catch(() => {})
  chmodSync(scratch, 0o700)
  rmSync(scratch, {recursive: true, force: true})
}
