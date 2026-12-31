import { useEffect, useState } from 'react'
import type { PqAPI } from '../../shared/pqApi'
import type { AppSnapshot, SyncEvent } from '../../shared/types'
import LoginScreen from './screens/LoginScreen'
import DeckScreen from './screens/DeckScreen'

export default function App() {
  const [snap, setSnap] = useState<AppSnapshot | null>(null)
  const [boot, setBoot] = useState('connecting to main process…')
  const [sync, setSync] = useState<SyncEvent>({ running: false, line: '', done: 0, total: 0 })
  const [updateText, setUpdateText] = useState<string | null>(null)

  useEffect(() => {
    let off: (() => void) | undefined
    let offSync: (() => void) | undefined
    ;(async () => {
      // installTauriBridge() injects window.pq only in the Tauri webview; without
      // __TAURI_INTERNALS__ say so in one sentence instead of crashing on `host.state`.
      const host = window.pq as PqAPI | undefined
      if (!host) {
        setBoot('brak mostu Tauri — uruchom aplikację przez pq.exe (START-dev.cmd albo START-pr.cmd)')
        return
      }
      try {
        setBoot('loading state…')
        const s = await host.state.load()
        setSnap(s)
        off = host.state.onChange(setSnap)
        const last = await host.sync.last()
        setSync(last)
        offSync = host.sync.onEvent(setSync)
      } catch (err) {
        setBoot(String(err))
      }
    })()
    return () => {
      off?.()
      offSync?.()
    }
  }, [])

  useEffect(() => {
    const host = window.pq as PqAPI | undefined
    if (!host?.update?.check) return
    let dead = false
    host.update.check().then((text) => {
      if (!dead && text) setUpdateText(text)
    }).catch(() => {})
    return () => { dead = true }
  }, [])

  // Accent lives on <html> so it reaches every screen (login included) and every
  // modal without threading a class through the tree; styles.css keys off it.
  const accent = snap?.ui?.accent
  useEffect(() => {
    if (accent) document.documentElement.dataset.accent = accent
  }, [accent])

  if (!snap) {
    return (
      <div className="app">
        <div className="blank">
          <div>
            pq
            <br />
            {boot}
          </div>
        </div>
      </div>
    )
  }

  return (
    <div className="app">
      {updateText ? (
        <div className="syncbar">
          <span>{updateText}</span>
          <button type="button" onClick={() => setUpdateText(null)}>zamknij</button>
        </div>
      ) : null}
      {sync.running || sync.line ? (
        <div className={sync.running ? 'syncbar' : 'syncbar dim'}>
          <span>{sync.line || 'pq · idle'}</span>
          {sync.total > 0 ? (
            <span>
              {sync.done}/{sync.total}
            </span>
          ) : null}
        </div>
      ) : null}
      {snap.user ? <DeckScreen snap={snap} /> : <LoginScreen snap={snap} />}
    </div>
  )
}
