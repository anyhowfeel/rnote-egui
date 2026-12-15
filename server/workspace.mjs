import { createServer } from 'node:http'
import { timingSafeEqual } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { pathToFileURL } from 'node:url'

// Each database is a single shared workspace. Names never become filesystem paths.
export function workspace(file, token) {
  if (!/^[\x21-\x7e]{24,256}$/.test(token ?? '')) throw Error('Set RNOTE_TOKEN to 24–256 printable ASCII characters without spaces')
  const expected = Buffer.from('Bearer ' + token)
  const db = new DatabaseSync(file)
  db.exec(`CREATE TABLE IF NOT EXISTS items(
    path TEXT PRIMARY KEY, parent TEXT, name TEXT, rev INTEGER, data BLOB
  ); CREATE INDEX IF NOT EXISTS children ON items(parent);
  INSERT OR IGNORE INTO items VALUES('',NULL,'',0,NULL)`)
  const server = createServer(async (req, res) => {
    const end = (status, data) => {
      res.writeHead(status, {'Cache-Control':'no-store'})
      res.end(data)
    }
    try {
      const auth = Buffer.from(req.headers.authorization ?? '')
      if (auth.length !== expected.length || !timingSafeEqual(auth, expected)) return end(401)
      const match = /^\/v1\/([0-9a-f]*)$/.exec(req.url)
      if (!match || match[1].length % 2 || match[1].length > 4096) return end(400)
      const path = Buffer.from(match[1], 'hex').toString()
      const parts = path.split('/')
      if (path && parts.some(p => !p.trim() || p === '.' || p === '..' || /[\\\x00-\x1f\ufffd]/.test(p) || p.length > 200)) return end(400)
      const name = parts.pop()
      const parent = parts.join('/')
      if (req.method === 'GET') {
        const row = db.prepare('SELECT rev,data FROM items WHERE path=?').get(path)
        if (!row) return end(404)
        if (row.rev) {
          res.setHeader('X-Revision', String(row.rev))
          return end(200, row.data)
        }
        return end(200, JSON.stringify(db.prepare('SELECT name,rev FROM items WHERE parent=? ORDER BY rev>0,name').all(path)))
      }
      if (!path || req.method !== 'PUT') return end(405)
      if (!db.prepare('SELECT 1 FROM items WHERE path=? AND rev=0').get(parent)) return end(404)
      if (req.headers['x-folder'] === '1') {
        const r = db.prepare('INSERT OR IGNORE INTO items VALUES(?,?,?,0,NULL)').run(path,parent,name)
        return end(r.changes ? 201 : 409)
      }
      const rev = Number(req.headers['x-revision'])
      if (!Number.isSafeInteger(rev) || rev < 0 || !name.endsWith('.rnote')) return end(400)
      const chunks = []
      let size = 0
      for await (const chunk of req) {
        size += chunk.length
        if (size > 128 * 1024 * 1024) return end(413)
        chunks.push(chunk)
      }
      if (!size) return end(400)
      const bytes = Buffer.concat(chunks)
      const r = rev === 0
        ? db.prepare('INSERT OR IGNORE INTO items VALUES(?,?,?,1,?)').run(path,parent,name,bytes)
        : db.prepare('UPDATE items SET data=?,rev=rev+1 WHERE path=? AND rev=?').run(bytes,path,rev)
      return end(r.changes ? 200 : 409)
    } catch (error) {
      console.error(error.message)
      end(500)
    }
  })
  return server.once('close', () => db.close())
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  workspace(process.env.RNOTE_DB ?? 'workspace.sqlite', process.env.RNOTE_TOKEN)
    .listen(Number(process.env.PORT ?? 8787), '127.0.0.1')
}
