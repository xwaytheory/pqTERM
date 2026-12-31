// Parity guards for the engine catalog.
//
// 1) parseGridIntent used to carry its own hand-maintained engine list that
//    silently drifted from ENGINE_ORDER (it missed 'cline' and 'shell', so
//    those engines could never be picked out of a typed grid command).
//    Every engine in ENGINE_ORDER must parse from a line.
// 2) The Rust catalog (crates/pq-core/src/engines.rs) must keep the same order
//    as ENGINE_ORDER in src/shared/types.ts.
import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { ENGINE_ORDER, parseGridIntent } from './types.ts'

const here = dirname(fileURLToPath(import.meta.url))
const rustSrc = readFileSync(
  join(here, '..', '..', 'crates', 'pq-core', 'src', 'engines.rs'),
  'utf8'
)

function rustEngineOrder(): string[] {
  const block = /pub const ENGINE_ORDER[^=]*=\s*\[([\s\S]*?)\];/.exec(rustSrc)
  assert.ok(block, 'crates/pq-core/src/engines.rs: ENGINE_ORDER not found')
  return [...block[1].matchAll(/EngineId::(\w+)/g)].map((m) => m[1].toLowerCase())
}

test('ENGINE_ORDER matches crates/pq-core/src/engines.rs', () => {
  assert.deepEqual([...ENGINE_ORDER], rustEngineOrder())
})

for (const id of ENGINE_ORDER) {
  test(`parseGridIntent recognizes '${id}'`, () => {
    // "pozostałym" arms the sibling-panes trigger, so the intent is not null.
    const intent = parseGridIntent(`${id} napisz: fix X pozostałym`)
    assert.ok(intent, `${id}: intent parsed`)
    assert.equal(intent.engine, id)
  })
}
