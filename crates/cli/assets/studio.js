'use strict'

const $ = (id) => document.getElementById(id)

const els = {
  status: $('status'),
  compile: $('btn-compile'),
  physical: $('btn-physical'),
  save: $('btn-save'),
  saveName: $('save-name'),
  topName: $('top-name'),
  examples: $('examples'),
  fileLabel: $('file-label'),
  dirty: $('dirty'),
  gutter: $('gutter'),
  highlight: $('highlight'),
  code: $('code'),
  cursor: $('cursor'),
  moduleLabel: $('module-label'),
  diagnostics: $('diagnostics'),
  stats: $('stats'),
  layer: $('layer'),
  layerLabel: $('layer-label'),
  overlay: $('overlay'),
  zoom: $('zoom'),
  fit: $('btn-fit'),
  canvas: $('canvas'),
  canvasWrap: $('canvas-wrap'),
  previewNote: $('preview-note'),
  toast: $('toast'),
}

const STARTER = `module xor_demo(
  input a,
  input b,
  output y
) {
  assign y = a ^ b;
}
`

const KEYWORDS = new Set([
  'module', 'input', 'output', 'inout', 'reg', 'wire', 'assign', 'always',
  'posedge', 'negedge', 'begin', 'end', 'if', 'else', 'case', 'default',
  'endcase', 'for', 'while', 'repeat', 'initial', 'parameter', 'localparam',
  'function', 'endfunction', 'task', 'endtask', 'generate', 'endgenerate',
  'integer', 'logic', 'signed', 'unsigned', 'true', 'false',
])

const COLORS = {
  stone: '#4b5563',
  dust: '#ef4444',
  repeater: '#f59e0b',
  torch: '#facc15',
  lamp: '#fde68a',
  lever: '#38bdf8',
  block: '#b91c1c',
}

const state = {
  source: '',
  dirty: false,
  busy: false,
  examples: [],
  currentExample: '',
  layers: [],
  size: [0, 0, 0],
  layer: 0,
  lastStats: null,
}

function escapeHtml(value) {
  return String(value).replace(/[&<>"']/g, (ch) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[ch]))
}

const NUM_RE = /(?:\d+'[bdhoBDHO][0-9a-fA-F_xXzZ]+|\d+)/y
const WORD_RE = /[A-Za-z_][A-Za-z0-9_$]*/y

function highlight(source) {
  let html = ''
  let i = 0
  while (i < source.length) {
    const ch = source[i]
    if (ch === '/' && source[i + 1] === '/') {
      let j = source.indexOf('\n', i)
      if (j < 0) j = source.length
      html += `<span class="tok-com">${escapeHtml(source.slice(i, j))}</span>`
      i = j
      continue
    }
    if (ch === '/' && source[i + 1] === '*') {
      let j = source.indexOf('*/', i + 2)
      j = j < 0 ? source.length : j + 2
      html += `<span class="tok-com">${escapeHtml(source.slice(i, j))}</span>`
      i = j
      continue
    }
    if (ch === '"') {
      let j = i + 1
      while (j < source.length) {
        if (source[j] === '\\') { j += 2; continue }
        if (source[j] === '"') { j += 1; break }
        if (source[j] === '\n') break
        j += 1
      }
      html += `<span class="tok-str">${escapeHtml(source.slice(i, j))}</span>`
      i = j
      continue
    }
    NUM_RE.lastIndex = i
    const number = NUM_RE.exec(source)
    if (number) {
      html += `<span class="tok-num">${escapeHtml(number[0])}</span>`
      i += number[0].length
      continue
    }
    WORD_RE.lastIndex = i
    const word = WORD_RE.exec(source)
    if (word) {
      const text = word[0]
      html += KEYWORDS.has(text)
        ? `<span class="tok-key">${text}</span>`
        : escapeHtml(text)
      i += text.length
      continue
    }
    html += escapeHtml(ch)
    i += 1
  }
  return html
}

async function api(path, body) {
  const options = body === undefined ? {} : {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  }
  const response = await fetch(path, options)
  const text = await response.text()
  let data = null
  if (text) {
    try { data = JSON.parse(text) } catch { throw new Error(text) }
  }
  if (!response.ok) {
    throw new Error((data && data.error) || `HTTP ${response.status}`)
  }
  return data
}

function setStatus(kind, text) {
  els.status.className = `status ${kind}`
  els.status.textContent = text
}

function setBusy(busy, text) {
  state.busy = busy
  els.compile.disabled = busy
  els.physical.disabled = busy
  els.save.disabled = busy
  if (busy) setStatus('busy', text || '处理中…')
}

function toast(message) {
  els.toast.hidden = false
  els.toast.textContent = message
  clearTimeout(toast._timer)
  toast._timer = setTimeout(() => { els.toast.hidden = true }, 4200)
}

function updateEditor() {
  const source = els.code.value
  state.source = source
  els.highlight.innerHTML = highlight(source) + '\n'
  const lineCount = Math.max(1, source.split('\n').length)
  els.gutter.textContent = Array.from({ length: lineCount }, (_, i) => i + 1).join('\n')
  syncScroll()
  updateCursor()
}

function syncScroll() {
  els.highlight.scrollTop = els.code.scrollTop
  els.highlight.scrollLeft = els.code.scrollLeft
  els.gutter.scrollTop = els.code.scrollTop
}

function updateCursor() {
  const position = els.code.selectionStart
  const before = els.code.value.slice(0, position)
  const line = before.split('\n').length
  const col = position - before.lastIndexOf('\n')
  els.cursor.textContent = `第 ${line} 行, 第 ${col} 列`
}

function markDirty() {
  state.dirty = true
  els.dirty.hidden = false
}

function setSource(source, label) {
  els.code.value = source
  els.fileLabel.textContent = label
  state.dirty = false
  els.dirty.hidden = true
  updateEditor()
}

async function refreshExamples() {
  const examples = await api('/api/examples')
  state.examples = Array.isArray(examples) ? examples : []
  els.examples.innerHTML = ''
  if (!state.examples.length) {
    els.examples.innerHTML = '<li class="muted">examples/ 下没有 .rf 文件</li>'
    return
  }
  for (const name of state.examples) {
    const item = document.createElement('li')
    const button = document.createElement('button')
    button.textContent = name
    if (name === state.currentExample) button.classList.add('active')
    button.addEventListener('click', async () => {
      if (state.busy) return
      try {
        await loadExample(name)
        await compile()
      } catch (error) {
        toast(error.message)
      }
    })
    item.appendChild(button)
    els.examples.appendChild(item)
  }
}

async function loadExample(name) {
  const example = await api(`/api/example?name=${encodeURIComponent(name)}`)
  state.currentExample = name
  setSource(example.source, `${name}.rf`)
  els.saveName.value = name
  await refreshExamples()
}

function topName() {
  const value = els.topName.value.trim()
  return value || null
}

async function compile() {
  if (state.busy) return
  setBusy(true, '编译中…')
  const started = performance.now()
  try {
    const result = await api('/api/compile', { source: els.code.value, top: topName() })
    renderDiagnostics(result.diags || [])
    renderStats(result.stats)
    state.lastStats = result.stats
    const elapsed = result.elapsedMs ?? Math.round(performance.now() - started)
    if (result.ok) {
      setStatus('ok', `编译通过 · ${elapsed > 0 ? `${elapsed} ms` : '<1 ms'}`)
      switchTab('stats')
    } else {
      setStatus('err', '编译失败')
      switchTab('diag')
    }
  } catch (error) {
    setStatus('err', '请求失败')
    toast(error.message)
  } finally {
    setBusy(false)
  }
}

async function physical() {
  if (state.busy) return
  setBusy(true, '物理构建中…（可能需要数分钟）')
  try {
    const result = await api('/api/physical', {
      source: els.code.value,
      top: topName(),
      save: true,
    })
    renderDiagnostics(result.diags || [])
    renderStats(result.stats, result.physical)
    state.lastStats = result.stats
    if (!result.ok) {
      setStatus('err', '物理构建失败')
      switchTab('diag')
      toast(result.error || '物理构建失败')
      return
    }
    switchTab('preview')
    setupPreview(result)
    const elapsed = result.physical.elapsedMs ?? 0
    setStatus('ok', `物理构建完成 · ${elapsed > 0 ? `${elapsed} ms` : '<1 ms'}`)
    if (result.physical.saved) {
      toast(`已导出 ${result.physical.saved}`)
    } else if (result.physical.saveError) {
      toast(result.physical.saveError)
    }
  } catch (error) {
    setStatus('err', '请求失败')
    toast(error.message)
  } finally {
    setBusy(false)
  }
}

async function save() {
  if (state.busy) return
  const name = els.saveName.value.trim() ||
    (state.lastStats && state.lastStats.module) || 'design'
  try {
    const result = await api('/api/save', { name, source: els.code.value })
    els.fileLabel.textContent = `${result.name}.rf`
    state.currentExample = result.name
    state.dirty = false
    els.dirty.hidden = true
    await refreshExamples()
    toast(`已保存到 ${result.path}`)
  } catch (error) {
    toast(error.message)
  }
}

function renderDiagnostics(diagnostics) {
  els.diagnostics.innerHTML = ''
  if (!diagnostics.length) {
    els.diagnostics.innerHTML = '<li class="empty">没有诊断信息。</li>'
    return
  }
  for (const diag of diagnostics) {
    const item = document.createElement('li')
    item.className = diag.level === 'warning' ? 'warning' : 'error'
    const loc = document.createElement('span')
    loc.className = 'diag-loc'
    loc.textContent = diag.line ? `${diag.line}:${diag.col || 1}` : '—'
    const code = document.createElement('span')
    code.className = 'diag-code'
    code.textContent = diag.code
    const message = document.createElement('span')
    message.className = 'diag-msg'
    message.textContent = diag.message
    item.append(loc, code, message)
    if (diag.line) {
      item.addEventListener('click', () => jumpTo(diag.line, diag.col || 1))
    }
    els.diagnostics.appendChild(item)
  }
}

function jumpTo(line, col) {
  const lines = els.code.value.split('\n')
  let position = 0
  for (let i = 0; i < line - 1 && i < lines.length; i++) {
    position += lines[i].length + 1
  }
  position += Math.max(0, (col || 1) - 1)
  els.code.focus()
  els.code.setSelectionRange(position, position)
  const target = (line - 1) * 22 - els.code.clientHeight / 2
  els.code.scrollTop = Math.max(0, target)
  syncScroll()
  updateCursor()
}

function chipList(ports) {
  if (!ports || !ports.length) return '<span class="muted">无</span>'
  return `<span class="chips">${ports.map((port) => {
    const width = port.width > 1 ? `[${port.width}]` : ''
    return `<span class="chip">${escapeHtml(port.name)}${width}</span>`
  }).join('')}</span>`
}

function renderStats(stats, physicalInfo) {
  if (!stats) return
  const rows = [
    ['模块', `<code>${escapeHtml(stats.module || '—')}</code>`],
    ['信号 / 位级门', `${stats.signals} / ${stats.bitGates}`],
    ['DFF', String(stats.dffs)],
    ['NAND 门', stats.nandGates == null ? '—' : String(stats.nandGates)],
    ['时序', stats.sequential == null ? '—' : (stats.sequential ? '是（含反馈）' : '否（纯组合）')],
    ['输入', chipList(stats.inputs)],
    ['输出', chipList(stats.outputs)],
  ]
  const physical = physicalInfo || stats.physical
  if (physical) {
    rows.push(['物理尺寸', `${physical.size[0]} × ${physical.size[1]} × ${physical.size[2]}`])
    rows.push(['方块总数', String(physical.blocks)])
    rows.push(['NAND 单元', String(physical.nandCells)])
    rows.push(['物理端口', `${physical.inputs} 入 / ${physical.outputs} 出`])
    rows.push(['构建用时', `${physical.buildMs} ms`])
    if (physical.saved) rows.push(['导出文件', `<code>${escapeHtml(physical.saved)}</code>`])
  }
  els.stats.innerHTML = rows
    .map(([key, value]) => `<dt>${key}</dt><dd>${value}</dd>`)
    .join('')
  els.moduleLabel.textContent = stats.module ? `${stats.module} · ${stats.bitGates} 位级门` : ''
}

function setupPreview(result) {
  state.layers = Array.isArray(result.layers) ? result.layers : []
  state.size = (result.physical && result.physical.size) || [0, 0, 0]
  const maxLayer = Math.max(0, (state.size[1] || 1) - 1)
  els.layer.max = String(maxLayer)
  let best = 0
  let bestCount = -1
  for (const layer of state.layers) {
    const count = layer.blocks.filter((block) => block[2] !== 'stone').length
    if (count > bestCount) {
      best = layer.y
      bestCount = count
    }
  }
  state.layer = Math.min(best, maxLayer)
  els.layer.value = String(state.layer)
  els.layerLabel.textContent = String(state.layer)
  const blocks = state.layers.reduce((total, layer) => total + layer.blocks.length, 0)
  els.previewNote.textContent =
    `${state.size[0]} × ${state.size[1]} × ${state.size[2]}，共 ${blocks} 个方块。` +
    '拖动 Y 层查看；勾选“叠加全部层”看整体走线。'
  fitPreview()
}

function fitPreview() {
  if (!state.size[0]) return
  els.zoom.value = 'fit'
  drawPreview()
}

function drawPreview() {
  const canvas = els.canvas
  const [sx, sy, sz] = state.size
  if (!sx || !sy) return
  const available = Math.max(200, els.canvasWrap.clientWidth - 2)
  const scale = els.zoom.value === 'fit'
    ? Math.max(0.5, available / sx)
    : Number(els.zoom.value) || 2
  const dpr = window.devicePixelRatio || 1
  const width = sx * scale
  const height = sz * scale
  canvas.width = Math.max(1, Math.round(width * dpr))
  canvas.height = Math.max(1, Math.round(height * dpr))
  canvas.style.width = `${width}px`
  canvas.style.height = `${height}px`
  const ctx = canvas.getContext('2d')
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  ctx.fillStyle = '#080b10'
  ctx.fillRect(0, 0, width, height)

  const overlay = els.overlay.checked
  const current = state.layers.filter((layer) => layer.y === state.layer)
  const others = state.layers.filter((layer) => layer.y !== state.layer)
  const ordered = overlay ? others.concat(current) : current

  for (const layer of ordered) {
    const isCurrent = layer.y === state.layer
    ctx.globalAlpha = overlay ? (isCurrent ? 1 : 0.16) : 1
    for (const block of layer.blocks) {
      ctx.fillStyle = COLORS[block[2]] || '#6b7280'
      ctx.fillRect(block[0] * scale, block[1] * scale, scale, scale)
    }
  }
  ctx.globalAlpha = 1

  if (scale >= 4) {
    ctx.strokeStyle = 'rgba(255,255,255,0.05)'
    ctx.lineWidth = 1
    ctx.beginPath()
    for (let x = 0; x <= sx; x++) {
      ctx.moveTo(x * scale + 0.5, 0)
      ctx.lineTo(x * scale + 0.5, height)
    }
    for (let z = 0; z <= sz; z++) {
      ctx.moveTo(0, z * scale + 0.5)
      ctx.lineTo(width, z * scale + 0.5)
    }
    ctx.stroke()
  }
}

function switchTab(name) {
  document.querySelectorAll('.tabs button').forEach((button) => {
    button.classList.toggle('active', button.dataset.tab === name)
  })
  document.querySelectorAll('.tab-panel').forEach((panel) => {
    panel.classList.toggle('active', panel.id === `tab-${name}`)
  })
  if (name === 'preview') {
    requestAnimationFrame(drawPreview)
  }
}

function bind() {
  els.code.addEventListener('input', () => {
    updateEditor()
    markDirty()
  })
  els.code.addEventListener('scroll', syncScroll)
  els.code.addEventListener('keyup', updateCursor)
  els.code.addEventListener('click', updateCursor)
  els.code.addEventListener('keydown', (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key === 'Enter') {
      event.preventDefault()
      compile()
      return
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
      event.preventDefault()
      save()
      return
    }
    if (event.key === 'Tab') {
      event.preventDefault()
      const start = els.code.selectionStart
      const end = els.code.selectionEnd
      if (event.shiftKey) {
        const lineStart = els.code.value.lastIndexOf('\n', start - 1) + 1
        if (els.code.value.slice(lineStart, lineStart + 2) === '  ') {
          els.code.setSelectionRange(lineStart, lineStart + 2)
          els.code.setRangeText('', lineStart, lineStart + 2, 'end')
          updateEditor()
          markDirty()
        }
      } else {
        els.code.setRangeText('  ', start, end, 'end')
        updateEditor()
        markDirty()
      }
      return
    }
    if (event.key === 'Enter' && !event.ctrlKey && !event.metaKey) {
      event.preventDefault()
      const position = els.code.selectionStart
      const value = els.code.value
      const lineStart = value.lastIndexOf('\n', position - 1) + 1
      const line = value.slice(lineStart, position)
      const indent = (line.match(/^\s*/) || [''])[0]
      const extra = /\{\s*$/.test(line) ? '  ' : ''
      const insert = `\n${indent}${extra}`
      els.code.setRangeText(insert, position, els.code.selectionEnd, 'end')
      updateEditor()
      markDirty()
    }
  })

  els.compile.addEventListener('click', compile)
  els.physical.addEventListener('click', physical)
  els.save.addEventListener('click', save)
  els.layer.addEventListener('input', () => {
    state.layer = Number(els.layer.value)
    els.layerLabel.textContent = String(state.layer)
    drawPreview()
  })
  els.overlay.addEventListener('change', drawPreview)
  els.zoom.addEventListener('change', drawPreview)
  els.fit.addEventListener('click', fitPreview)
  els.canvasWrap.addEventListener('scroll', () => {})
  window.addEventListener('resize', () => {
    if (els.zoom.value === 'fit' && state.size[0]) drawPreview()
  })

  document.querySelectorAll('.tabs button').forEach((button) => {
    button.addEventListener('click', () => switchTab(button.dataset.tab))
  })
}

async function init() {
  bind()
  setSource(STARTER, '未命名.rf')
  try {
    await refreshExamples()
    const start = state.examples.includes('xor1') ? 'xor1' : state.examples[0]
    if (start) await loadExample(start)
  } catch (error) {
    toast(`加载示例失败：${error.message}`)
  }
  await compile()
}

init()
