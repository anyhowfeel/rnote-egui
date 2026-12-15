import test from 'node:test'
import assert from 'node:assert/strict'
import { workspace } from './workspace.mjs'

test('two clients can browse and publish without losing concurrent edits', async t => {
  const token = 'example-test-workspace-key'
  const server = workspace(':memory:', token)
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  t.after(() => server.close())
  function call(path, body, headers = {}) {
    return fetch('http://127.0.0.1:' + server.address().port + '/v1/' + Buffer.from(path).toString('hex'), {
      method: body === undefined ? 'GET' : 'PUT', body,
      headers: {authorization:'Bearer ' + token, ...headers}
    })
  }
  const folder = {'x-folder':'1'}
  assert.equal((await call('', undefined, {authorization:''})).status,401)
  assert.equal((await call('a/b','',folder)).status,404)
  assert.equal((await call('..','',folder)).status,400)
  assert.equal((await call('Équipe','',folder)).status,201)
  assert.equal((await call('Équipe','',folder)).status,409)
  const file = 'Équipe/A.rnote'
  const put = (rev, body) => call(file, body, {'x-revision':String(rev)})
  assert.equal((await put(0,'first')).status,200)
  assert.equal((await put(0,'overwrite')).status,409)
  assert.deepEqual(await (await call('Équipe')).json(),[{name:'A.rnote',rev:1}])
  const results = await Promise.all([put(1,'alice'),put(1,'bob')])
  assert.deepEqual(results.map(r=>r.status).sort(),[200,409])
  const latest = await call(file)
  assert.equal(latest.headers.get('x-revision'),'2')
  assert.equal(await latest.text(),results[0].ok ? 'alice' : 'bob')
})
