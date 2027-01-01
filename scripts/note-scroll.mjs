// node scripts/note-scroll.mjs [--static] from repository root
import assert from 'node:assert/strict'
import {readFileSync,realpathSync} from 'node:fs'
const read = path => readFileSync(path,'utf8')
const app = read('src/app/App.tsx')
const css = read('src/style.css')
const editor = read('src/features/notes/NoteEditor.tsx')
assert.match(app, /className="research-note-pane"[\s\S]*?<div hidden=\{compact && vaultNoteView !== "content"\}><NoteEditor/)
assert.match(editor, /className="notes"/)
assert.match(editor, /EditorView.lineWrapping/)
assert.match(css, /\.research-note-pane > div:not\(\[hidden\]\) \{ display: flex; flex: 1; min-height: 0; \}/)
assert.match(css, /\.cm-scroller\s*\{\s*overflow: auto/)
assert.match(css, /\.note-grid article\s*\{\s*overflow: auto/)
console.log('PASS source structure and CSS contract only')
if (process.argv.includes('--static')) process.exit(0)

const {chromium} = await import('playwright')
const {createServer} = await import('vite')
const react = (await import('@vitejs/plugin-react')).default
const server = await createServer({configFile:false, plugins:[react()],
  cacheDir:process.env.RWB_TEST_CACHE || '.test-cache/note-scroll',
  server:{host:'127.0.0.1',port:0,strictPort:false,hmr:false,
    fs:{allow:[process.cwd(),realpathSync('node_modules')]}}})
let browser
try {
  await server.listen()
  browser = await chromium.launch(process.env.RWB_TEST_BROWSER
    ? {executablePath:process.env.RWB_TEST_BROWSER} : {})
  for (const [width,height] of [[1366,768],[960,660],[1920,1080]]) {
    const p = await browser.newPage({viewport:{width,height}})
    const errors = []
    p.on('pageerror',e=>errors.push(e.message))
    p.on('response',r=>{if(r.status()>=400) errors.push(`${r.status()} ${r.url()}`)})
    p.setDefaultTimeout(7000)
    const url = server.resolvedUrls.local[0]+'scripts/note-scroll.html'
    await p.route('**/*', r => r.request().url().startsWith(server.resolvedUrls.local[0]) ? r.continue() : r.abort())
    await p.goto(url)
    const button = name => p.getByRole('button',{name,exact:true}).click()
    const cm = p.locator('.note-editor .cm-scroller')
    const article = p.locator('.note-grid > article')
    const messages = p.locator('.agent-panel > .messages')
    const input = p.locator('.cm-content')
    const top = el => el.evaluate(e=>e.scrollTop)
    const reset = el => el.evaluate(e=>{e.scrollTop=0})
    async function moved(el) {
      await p.waitForFunction(e=>e.scrollTop>0,await el.elementHandle())
    }
    async function wheel(el) {
      await reset(el)
      await el.hover()
      await p.mouse.wheel(0,340)
      await moved(el)
    }
    async function check(el) {
      await el.waitFor()
      const bounds = await el.evaluate(e=>[e.clientHeight,e.scrollHeight,e.getBoundingClientRect().bottom])
      console.log(width,await el.getAttribute('class'),bounds)
      assert(bounds[0]>0 && bounds[1]>bounds[0] && bounds[2]<=height)
      await wheel(el)
      const gutter = await el.evaluate(e=>e.offsetWidth-e.clientWidth)
      if (gutter>4) {
        await reset(el)
        const b = await el.boundingBox()
        const x = b.x+b.width-gutter/2
        await p.mouse.move(x,b.y+7)
        await p.mouse.down()
        await p.mouse.move(x,b.y+b.height*0.6,{steps:10})
        await p.mouse.up()
        await moved(el)
      } else console.log('SKIP native thumb (no measurable gutter)')
      // Exercise the scroll range even when headless Chromium hides the native thumb.
      await el.evaluate(e=>{e.scrollTop=e.scrollHeight})
      await p.waitForFunction(e=>{
        const tail = [...e.querySelectorAll('p,.cm-line')].find(x=>x.textContent.includes('SCROLL-TAIL'))
        if(!tail) {e.scrollTop=e.scrollHeight;return false}
        const r=tail.getBoundingClientRect(), b=e.getBoundingClientRect()
        if(r.bottom>b.bottom+1) {e.scrollTop=e.scrollHeight;return false}
        return r.top>=b.top
      },await el.elementHandle())
      assert(await p.evaluate(()=>document.documentElement.scrollHeight<=innerHeight &&
        document.documentElement.scrollWidth<=innerWidth && !scrollY &&
        !document.querySelector('.research-note-pane').scrollTop))
      await reset(el)
    }
    await input.waitFor()
    await p.evaluate(()=>document.fonts.ready)
    // Revert the wrapper to its original block layout for a negative control.
    const baseline = await p.addStyleTag({content:
      '.research-note-pane > div:not([hidden]) {display:block;flex:0 1 auto;min-height:auto}'})
    for (const owner of [cm,article]) {
      if (owner===article) await button('阅读')
      await owner.waitFor()
      const clipped = await owner.evaluate(e=>e.getBoundingClientRect().bottom >
        e.closest('.research-note-pane').getBoundingClientRect().bottom + 5)
      console.log('baseline clipped',width,clipped)
      assert(clipped,'baseline did not reproduce clipping')
    }
    await baseline.evaluate(e=>e.remove())
    await button('编辑正文')
    await wheel(messages)
    const right = await top(messages)
    await check(cm)
    await input.focus()
    await p.keyboard.press('Control+Home')
    await p.keyboard.insertText('DRAFT ')
    await p.keyboard.press('PageDown')
    await moved(cm)
    await p.keyboard.press('End')
    await p.keyboard.press('Control+End')
    await p.waitForFunction(()=>[...document.querySelectorAll('.cm-line')].some(x=>
      x.textContent.includes('SCROLL-TAIL') && x.getBoundingClientRect().bottom<=document.querySelector('.cm-scroller').getBoundingClientRect().bottom+1))
    assert(await input.evaluate(e=>e===document.activeElement))
    await button('阅读')
    await check(article)
    if(width===1366 && process.env.RWB_TEST_ARTIFACTS)
      await p.screenshot({path:process.env.RWB_TEST_ARTIFACTS+'/note-reading.png'})
    await article.locator('a').first().focus()
    await p.keyboard.press('PageDown')
    await moved(article)
    await p.keyboard.press('End')
    await p.waitForFunction(e=>e.scrollTop+e.clientHeight>=e.scrollHeight-1,await article.elementHandle())
    assert.equal(await top(messages),right)
    await button('编辑正文')
    await button('笔记编辑更多操作')
    await p.getByText('预览',{exact:true}).click()
    await check(cm)
    await check(article)
    await button('Agent')
    await check(cm)
    await button('B')
    await p.waitForFunction(()=>document.querySelector('.cm-content').textContent.includes('Second note'))
    await button('A')
    await p.waitForFunction(()=>document.querySelector('.cm-content').textContent.includes('DRAFT'))
    await check(cm)
    if(width===1366 && process.env.RWB_TEST_ARTIFACTS)
      await p.screenshot({path:process.env.RWB_TEST_ARTIFACTS+'/note-editor.png'})
    assert.deepEqual(errors,[],'browser errors or missing resources')
    console.log('PASS',width,height)
    await p.close()
  }
} finally {
  await browser?.close()
  await server.close()
}
