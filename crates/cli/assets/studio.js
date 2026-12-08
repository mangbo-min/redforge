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
  ioInputs: $('io-inputs'),
  ioOutputs: $('io-outputs'),
  ioNote: $('io-note'),
  eval: $('btn-eval'),
  evalZero: $('btn-eval-zero'),
  segWrap: $('seg-wrap'),
  segCanvas: $('seg-canvas'),
  segNote: $('seg-note'),
  portMap: $('port-map'),
  wizardTable: $('wizard-table'),
  wizardCode: $('wizard-code'),
  wizardInsert: $('btn-wizard-insert'),
  learnTemplate: $('learn-template'),
  templateInsert: $('btn-template-insert'),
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
  'and', 'or', 'xor', 'not',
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
  evalBusy: false,
  lastEval: null,
  lastPorts: null,
  wizardBits: [0, 0, 0, 0],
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
  let autoEval = false
  try {
    const result = await api('/api/compile', { source: els.code.value, top: topName() })
    renderDiagnostics(result.diags || [])
    renderStats(result.stats)
    renderIo(result.stats)
    state.lastStats = result.stats
    const elapsed = result.elapsedMs ?? Math.round(performance.now() - started)
    if (result.ok) {
      setStatus('ok', `编译通过 · ${elapsed > 0 ? `${elapsed} ms` : '<1 ms'}`)
      switchTab('stats')
      autoEval = !result.stats.sequential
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
  if (autoEval) evalIo()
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
    renderPortMap(result.ports)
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

function renderIo(stats) {
  state.lastEval = null
  els.segWrap.hidden = true
  els.ioOutputs.innerHTML = '<p class="muted">求值后显示输出。</p>'
  if (!stats) {
    els.ioInputs.innerHTML = '<p class="muted">还没有编译。</p>'
    els.ioNote.textContent = ''
    els.eval.disabled = true
    els.evalZero.disabled = true
    return
  }
  const inputs = stats.inputs || []
  els.ioInputs.innerHTML = ''
  if (!inputs.length) {
    els.ioInputs.innerHTML = '<p class="muted">当前设计没有输入端口。</p>'
  } else {
    for (const port of inputs) {
      const row = document.createElement('div')
      row.className = 'io-row'
      const label = document.createElement('label')
      label.textContent = port.width > 1 ? `${port.name}[${port.width - 1}:0]` : port.name
      const input = document.createElement('input')
      input.dataset.port = port.name
      if (port.width > 1) {
        input.type = 'number'
        input.min = '0'
        input.max = String(Math.pow(2, port.width) - 1)
        input.value = '0'
        input.step = '1'
      } else {
        input.type = 'checkbox'
        input.checked = false
      }
      row.append(label, input)
      els.ioInputs.appendChild(row)
    }
  }
  const sequential = !!stats.sequential
  els.eval.disabled = sequential
  els.evalZero.disabled = sequential
  els.ioNote.textContent = sequential
    ? '时序设计暂不支持组合求值；M5-b 会增加逐拍波形与时钟激励。'
    : '输入值按端口宽度解释，bit 0 在最低位。'
}

function readIoInputs() {
  const values = {}
  els.ioInputs.querySelectorAll('[data-port]').forEach((input) => {
    values[input.dataset.port] = input.type === 'checkbox'
      ? (input.checked ? 1 : 0)
      : (Number(input.value) || 0)
  })
  return values
}

function zeroIoInputs() {
  els.ioInputs.querySelectorAll('[data-port]').forEach((input) => {
    if (input.type === 'checkbox') input.checked = false
    else input.value = '0'
  })
}

async function evalIo() {
  if (state.evalBusy || state.busy || !state.lastStats) return
  state.evalBusy = true
  els.eval.disabled = true
  els.evalZero.disabled = true
  els.ioNote.textContent = '求值中…'
  try {
    const result = await api('/api/eval', {
      source: els.code.value,
      top: topName(),
      inputs: readIoInputs(),
    })
    renderDiagnostics(result.diags || [])
    if (!result.ok) {
      els.ioOutputs.innerHTML = `<p class="muted">${escapeHtml(result.error || '求值失败')}</p>`
      els.ioNote.textContent = result.error || '求值失败'
      return
    }
    state.lastEval = result
    renderEvalOutputs(result.outputs || [])
    const elapsed = result.elapsedMs ?? 0
    els.ioNote.textContent = `求值完成 · ${elapsed > 0 ? `${elapsed} ms` : '<1 ms'}`
  } catch (error) {
    els.ioNote.textContent = error.message
    toast(error.message)
  } finally {
    state.evalBusy = false
    const sequential = !!(state.lastStats && state.lastStats.sequential)
    els.eval.disabled = sequential
    els.evalZero.disabled = sequential
  }
}

function renderEvalOutputs(outputs) {
  els.ioOutputs.innerHTML = ''
  if (!outputs.length) {
    els.ioOutputs.innerHTML = '<p class="muted">当前设计没有输出端口。</p>'
    els.segWrap.hidden = true
    return
  }
  for (const output of outputs) {
    const row = document.createElement('div')
    row.className = 'io-output'
    const name = document.createElement('code')
    name.textContent = output.name
    const value = document.createElement('span')
    value.className = 'io-value'
    value.textContent = output.width > 1
      ? `${output.value} / 0x${Number(output.value).toString(16).toUpperCase()}`
      : String(output.value)
    const bits = document.createElement('span')
    bits.className = 'io-bits'
    bits.textContent = output.bits.slice().reverse().map((bit) => (bit ? '1' : '0')).join('')
    row.append(name, value, bits)
    els.ioOutputs.appendChild(row)
  }

  const seg = outputs.find((output) => output.name === 'seg' && output.width === 7)
  if (seg) {
    drawSeg(seg.bits)
    els.segWrap.hidden = false
    els.segNote.textContent =
      `seg = 0b${seg.bits.slice().reverse().map((bit) => (bit ? '1' : '0')).join('')}`
  } else {
    els.segWrap.hidden = true
  }
}

function drawSeg(bits) {
  const canvas = els.segCanvas
  const width = 160
  const height = 260
  const dpr = window.devicePixelRatio || 1
  canvas.width = Math.round(width * dpr)
  canvas.height = Math.round(height * dpr)
  canvas.style.width = `${width}px`
  canvas.style.height = `${height}px`
  const ctx = canvas.getContext('2d')
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  ctx.fillStyle = '#080b10'
  ctx.fillRect(0, 0, width, height)
  const segments = [
    [30, 20, 130, 20],   // a
    [140, 30, 140, 120], // b
    [140, 140, 140, 230],// c
    [30, 240, 130, 240], // d
    [20, 140, 20, 230],  // e
    [20, 30, 20, 120],   // f
    [30, 130, 130, 130], // g
  ]
  ctx.lineCap = 'round'
  ctx.lineWidth = 18
  const stroke = ([x1, y1, x2, y2]) => {
    ctx.beginPath()
    ctx.moveTo(x1, y1)
    ctx.lineTo(x2, y2)
    ctx.stroke()
  }
  ctx.strokeStyle = '#263243'
  ctx.shadowBlur = 0
  segments.forEach(stroke)
  ctx.strokeStyle = '#ff5c5c'
  ctx.shadowColor = '#ff5c5c'
  ctx.shadowBlur = 12
  segments.forEach((segment, index) => {
    if (bits[index]) stroke(segment)
  })
  ctx.shadowBlur = 0
}

function renderPortMap(ports) {
  state.lastPorts = ports
  if (!ports) return
  const groups = [
    ['输入（拉杆）', ports.inputs || []],
    ['输出（红石灯）', ports.outputs || []],
  ]
  let html = ''
  for (const [title, list] of groups) {
    html += `<div class="port-group"><div class="port-title">${title}</div><ul>`
    if (!list.length) {
      html += '<li class="muted">（无）</li>'
    }
    for (const port of list) {
      const kind = port.kind === 'lamp' ? '红石灯' : '拉杆'
      html += `<li><code>${escapeHtml(port.name)}[${port.bit}]</code>` +
        `<span class="port-kind">${kind}</span>` +
        `<span class="port-pos">(${port.x}, ${port.y}, ${port.z})</span></li>`
    }
    html += '</ul></div>'
  }
  els.portMap.innerHTML = html
}

const LEARN_TEMPLATE = `module my_logic (
  input  a,
  input  b,
  output y
) {
  // and / or / xor / not 是白话写法，和 & | ^ ~ 等价
  assign y = a and not b;
}
`

function truthTableExpr(bits) {
  const terms = []
  for (let row = 0; row < 4; row++) {
    if (!bits[row]) continue
    const a = (row >> 1) & 1
    const b = row & 1
    const an = a ? 'a' : 'not a'
    const bn = b ? 'b' : 'not b'
    terms.push(`(${an} and ${bn})`)
  }
  if (!terms.length) return "1'b0"
  if (terms.length === 4) return "1'b1"
  return terms.join(' or ')
}

function truthTableCode(bits) {
  return `module truth_table (
  input  a,
  input  b,
  output y
) {
  // 真值表：00=${bits[0]} 01=${bits[1]} 10=${bits[2]} 11=${bits[3]}
  assign y = ${truthTableExpr(bits)};
}
`
}

function renderWizard() {
  if (!els.wizardTable) return
  els.wizardTable.innerHTML = ''
  for (let row = 0; row < 4; row++) {
    const a = (row >> 1) & 1
    const b = row & 1
    const div = document.createElement('div')
    div.className = 'wizard-row'
    const bits = document.createElement('span')
    bits.className = 'bits'
    bits.textContent = `a=${a} b=${b}`
    const label = document.createElement('span')
    label.className = 'val'
    label.textContent = '输出 y'
    const toggle = document.createElement('button')
    toggle.className = `wizard-toggle${state.wizardBits[row] ? ' on' : ''}`
    toggle.textContent = state.wizardBits[row] ? '1' : '0'
    toggle.addEventListener('click', () => {
      state.wizardBits[row] = state.wizardBits[row] ? 0 : 1
      renderWizard()
    })
    div.append(bits, label, toggle)
    els.wizardTable.appendChild(div)
  }
  els.wizardCode.textContent = truthTableCode(state.wizardBits)
}

function insertLearnSource(source, label) {
  setSource(source, label)
  markDirty()
  els.code.focus()
  toast('已载入编辑器，按 Ctrl+Enter 编译')
}

function initLearn() {
  if (!els.wizardTable) return
  els.learnTemplate.textContent = LEARN_TEMPLATE
  els.wizardInsert.addEventListener('click', () => {
    insertLearnSource(truthTableCode(state.wizardBits), 'truth_table.rf')
  })
  els.templateInsert.addEventListener('click', () => {
    insertLearnSource(LEARN_TEMPLATE, 'my_logic.rf')
  })
  renderWizard()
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
  if (name === 'io' && state.lastEval) {
    const seg = (state.lastEval.outputs || []).find(
      (output) => output.name === 'seg' && output.width === 7,
    )
    if (seg) requestAnimationFrame(() => drawSeg(seg.bits))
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
  els.eval.addEventListener('click', evalIo)
  els.evalZero.addEventListener('click', () => {
    zeroIoInputs()
    evalIo()
  })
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
  initLearn()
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
