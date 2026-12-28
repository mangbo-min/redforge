'use strict'

const $ = (id) => document.getElementById(id)

const els = {
  status: $('status'),
  compile: $('btn-compile'),
  physical: $('btn-physical'),
  physicalLayout: $('physical-layout'),
  dotMatrixBtn: $('btn-dotmatrix'),
  dotMatrixSize: $('dotmatrix-size'),
  dotMatrixText: $('dotmatrix-text'),
  dotMatrixFont: $('dotmatrix-font'),
  buildFailure: $('build-failure'),
  failureKind: $('failure-kind'),
  failureMessage: $('failure-message'),
  failureDetail: $('failure-detail'),
  failureAttemptsWrap: $('failure-attempts-wrap'),
  failureAttemptCount: $('failure-attempt-count'),
  failureAttempts: $('failure-attempts'),
  failureHint: $('failure-hint'),
  retryPhysical: $('btn-retry-physical'),
  save: $('btn-save'),
  saveName: $('save-name'),
  topName: $('top-name'),
  topModules: $('top-modules'),
  examples: $('examples'),
  projectFiles: $('project-files'),
  projectRoot: $('project-root'),
  refresh: $('btn-refresh'),
  newFile: $('btn-new'),
  saveAs: $('btn-save-as'),
  fileTabs: $('file-tabs'),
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
  waveTicks: $('wave-ticks'),
  waveStimulus: $('wave-stimulus'),
  waveNote: $('wave-note'),
  waveCanvas: $('wave-canvas'),
  waveRun: $('btn-wave-run'),
  waveZero: $('btn-wave-zero'),
  portMap: $('port-map'),
  wizardTable: $('wizard-table'),
  wizardCode: $('wizard-code'),
  wizardInsert: $('btn-wizard-insert'),
  learnTemplate: $('learn-template'),
  templateInsert: $('btn-template-insert'),
  blocksBtn: $('btn-blocks'),
  blockOverlay: $('block-overlay'),
  blockCanvas: $('block-canvas'),
  blockWires: $('block-wires'),
  blockHint: $('block-hint'),
  blockEmpty: $('block-empty'),
  blocksCode: $('btn-blocks-code'),
  blocksClear: $('btn-blocks-clear'),
  blocksClose: $('btn-blocks-close'),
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

// 与 redforge-core 词法器保持一致（函数体用 `{}`，没有 endfunction/begin/end）。
const KEYWORDS = new Set([
  'module', 'input', 'output', 'wire', 'reg', 'assign', 'always',
  'posedge', 'negedge', 'or', 'and', 'not', 'xor', 'if', 'else', 'case',
  'default', 'for', 'cell', 'signed', 'function', 'integer', 'genvar',
])

// 内置标准单元 ID（`cell rs_and2 u(...)`）。
const STANDARD_CELLS = new Set([
  'rs_not', 'rs_buf', 'rs_and2', 'rs_or2', 'rs_xor2', 'rs_nand2', 'rs_nor2',
  'rs_mux2', 'rs_dff',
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
  files: new Map(),
  open: [],
  active: '',
  root: '',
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
  lastWave: null,
  waveSignature: '',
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
    // `@redstone(...)` module attribute keyword.
    if (ch === '@' && source.startsWith('@redstone', i) &&
        !/[A-Za-z0-9_$]/.test(source[i + 9] || '')) {
      html += '<span class="tok-key">@redstone</span>'
      i += 9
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
      html += KEYWORDS.has(text) || STANDARD_CELLS.has(text)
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
  if (els.dotMatrixBtn) els.dotMatrixBtn.disabled = busy
  els.save.disabled = busy
  if (els.saveAs) els.saveAs.disabled = busy
  if (els.refresh) els.refresh.disabled = busy
  if (els.newFile) els.newFile.disabled = busy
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

function syncEditorToFile() {
  if (!state.active) return
  const file = state.files.get(state.active)
  if (file) file.source = els.code.value
}

function anyDirty() {
  for (const file of state.files.values()) {
    if (file.dirty) return true
  }
  return false
}

function markDirty() {
  if (state.active) {
    const file = state.files.get(state.active)
    if (file) file.dirty = true
  }
  state.dirty = true
  els.dirty.hidden = false
  renderTabs()
  renderProjectFiles()
}

function openFile(path) {
  if (!state.files.has(path)) return false
  if (state.active === path) {
    els.fileLabel.textContent = path
    return true
  }
  syncEditorToFile()
  state.active = path
  if (!state.open.includes(path)) state.open.push(path)
  const file = state.files.get(path)
  els.code.value = file.source
  els.fileLabel.textContent = path
  state.dirty = !!file.dirty
  els.dirty.hidden = !file.dirty
  els.saveName.value = path
  updateEditor()
  renderTabs()
  renderProjectFiles()
  els.code.focus()
  return true
}

function setSource(source, label) {
  const path = label.includes('/') ? label : `examples/${label}`
  syncEditorToFile()
  state.files.set(path, { source, dirty: true })
  state.active = ''
  openFile(path)
  markDirty()
}

function renderProjectFiles() {
  if (!els.projectFiles) return
  els.projectFiles.innerHTML = ''
  const paths = [...state.files.keys()].sort()
  if (!paths.length) {
    els.projectFiles.innerHTML = '<li class="muted">工程里没有 .rf 文件</li>'
    return
  }
  for (const path of paths) {
    const file = state.files.get(path)
    const item = document.createElement('li')
    const button = document.createElement('button')
    const name = document.createElement('span')
    name.className = 'file-name'
    name.textContent = path
    button.title = path
    button.appendChild(name)
    if (file && file.dirty) {
      const dot = document.createElement('span')
      dot.className = 'file-dirty'
      dot.textContent = '●'
      dot.title = '未保存'
      button.appendChild(dot)
    }
    if (path === state.active) button.classList.add('active')
    button.addEventListener('click', () => {
      if (!state.busy) openFile(path)
    })
    item.appendChild(button)
    els.projectFiles.appendChild(item)
  }
}

function renderTabs() {
  if (!els.fileTabs) return
  els.fileTabs.innerHTML = ''
  for (const path of state.open) {
    const file = state.files.get(path)
    if (!file) continue
    const tab = document.createElement('div')
    tab.className = `file-tab${path === state.active ? ' active' : ''}`
    const name = document.createElement('span')
    name.className = 'tab-name'
    name.textContent = path
    name.title = path
    name.addEventListener('click', () => {
      if (!state.busy) openFile(path)
    })
    tab.appendChild(name)
    if (file.dirty) {
      const dot = document.createElement('span')
      dot.className = 'tab-dirty'
      dot.textContent = '●'
      dot.title = '未保存'
      tab.appendChild(dot)
    }
    const close = document.createElement('span')
    close.className = 'tab-close'
    close.textContent = '×'
    close.title = '关闭标签（不删除文件）'
    close.addEventListener('click', (event) => {
      event.stopPropagation()
      closeTab(path)
    })
    tab.appendChild(close)
    els.fileTabs.appendChild(tab)
  }
}

function closeTab(path) {
  const file = state.files.get(path)
  if (file && file.dirty && !window.confirm(`${path} 有未保存修改，仍要关闭标签吗？`)) {
    return
  }
  if (state.active === path) syncEditorToFile()
  state.open = state.open.filter((open) => open !== path)
  if (state.active === path) {
    state.active = ''
    const next = state.open[state.open.length - 1] || [...state.files.keys()].sort()[0] || ''
    if (next) {
      openFile(next)
    } else {
      els.code.value = ''
      els.fileLabel.textContent = '未打开文件'
      state.dirty = false
      els.dirty.hidden = true
      updateEditor()
    }
  }
  renderTabs()
  renderProjectFiles()
}

async function refreshProject() {
  if (state.busy) return
  if (anyDirty() && !window.confirm('有未保存修改，刷新会用磁盘内容覆盖它们。继续？')) return
  const data = await api('/api/project')
  state.root = data.root || ''
  els.projectRoot.textContent = state.root
  const files = Array.isArray(data.files) ? data.files : []
  state.files = new Map(files.map((file) => [file.path, { source: file.source, dirty: false }]))
  state.open = state.open.filter((path) => state.files.has(path))
  if (state.active && state.files.has(state.active)) {
    const file = state.files.get(state.active)
    els.code.value = file.source
    state.dirty = false
    els.dirty.hidden = true
    updateEditor()
  } else {
    state.active = ''
  }
  renderProjectFiles()
  renderTabs()
  if (!state.active) {
    const preferred = ['examples/xor1.rf', ...[...state.files.keys()].sort()].find((path) =>
      state.files.has(path))
    if (preferred) {
      openFile(preferred)
      const stem = preferred.split('/').pop().replace(/\.rf$/i, '')
      const file = state.files.get(preferred)
      if (file && new RegExp(`\\bmodule\\s+${stem}\\b`).test(file.source)) {
        els.topName.value = stem
      }
    } else {
      setSource(STARTER, 'untitled.rf')
    }
  }
}

function newProjectFile() {
  const raw = window.prompt(
    '新文件路径（相对工程根目录）',
    'examples/new_module.rf',
  )
  if (!raw) return
  const path = raw.trim().replace(/\\/g, '/')
  if (!/\.rf$/i.test(path)) {
    toast('文件名必须以 .rf 结尾')
    return
  }
  if (state.files.has(path)) {
    openFile(path)
    return
  }
  const stem = path.split('/').pop().replace(/\.rf$/i, '')
  const moduleName = stem.replace(/[^A-Za-z0-9_]/g, '_').replace(/^([^A-Za-z_])/, 'm_$1') || 'module_new'
  const source = `module ${moduleName} (\n  input  a,\n  output y\n) {\n  assign y = a;\n}\n`
  state.files.set(path, { source, dirty: true })
  openFile(path)
  markDirty()
  toast(`已创建 ${path}（按 Ctrl+S 写入磁盘）`)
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
        await openExample(name)
        await compile()
      } catch (error) {
        toast(error.message)
      }
    })
    item.appendChild(button)
    els.examples.appendChild(item)
  }
}

async function openExample(name) {
  const path = `examples/${name}.rf`
  if (!state.files.has(path)) {
    const example = await api(`/api/example?name=${encodeURIComponent(name)}`)
    state.files.set(path, { source: example.source, dirty: false })
  }
  state.currentExample = name
  openFile(path)
  const stem = path.split('/').pop().replace(/\.rf$/i, '')
  const file = state.files.get(path)
  if (file && new RegExp(`\\bmodule\\s+${stem}\\b`).test(file.source)) {
    els.topName.value = stem
  }
}

function topName() {
  const value = els.topName.value.trim()
  return value || null
}

function projectPayload() {
  syncEditorToFile()
  const files = [...state.files.entries()].map(([name, file]) => ({
    name,
    source: file.source,
  }))
  return { files, top: topName() }
}

async function compile() {
  if (state.busy) return
  clearBuildFailure()
  setBusy(true, '编译中…')
  const started = performance.now()
  let autoEval = false
  try {
    const result = await api('/api/compile', projectPayload())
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

const FAILURE_LABELS = {
  route_failed: '布线失败',
  net_not_connected: '连通性复核失败',
  physical_verify_failed: '物理自检失败',
  sequential_unsupported: '时序不支持',
  bad_arity: '位级展开异常',
  display_needs_seven_outputs: '七段夹具不匹配',
  too_large: '超出板面',
  no_design: '没有可布线设计',
}

function layoutLabel(value) {
  return { auto: '自动', layered: '分层', linear: '线性' }[value] || value || '自动'
}

function clearBuildFailure() {
  if (els.buildFailure) els.buildFailure.hidden = true
}

function renderBuildFailure(failure, fallback) {
  if (!failure) {
    clearBuildFailure()
    return
  }
  els.buildFailure.hidden = false
  els.failureKind.textContent = FAILURE_LABELS[failure.kind] || failure.kind || '构建失败'
  els.failureMessage.textContent = failure.message || fallback || '物理构建失败'
  const detail = []
  if (failure.net) detail.push(['网络', `<code>${escapeHtml(failure.net)}</code>`])
  if (Array.isArray(failure.from)) detail.push(['起点', `(${failure.from.join(', ')})`])
  if (Array.isArray(failure.to)) detail.push(['终点', `(${failure.to.join(', ')})`])
  if (failure.gate) detail.push(['门', `<code>${escapeHtml(failure.gate)}</code>`])
  if (failure.op) detail.push(['运算', escapeHtml(failure.op)])
  if (failure.expected != null) detail.push(['期望输入', String(failure.expected)])
  if (failure.actual != null) detail.push(['实际输入', String(failure.actual)])
  els.failureDetail.innerHTML = detail.map(([key, value]) => `<dt>${key}</dt><dd>${value}</dd>`).join('')
  els.failureDetail.hidden = detail.length === 0
  const attempts = Array.isArray(failure.attempts) ? failure.attempts : []
  els.failureAttemptsWrap.hidden = attempts.length === 0
  els.failureAttemptCount.textContent = String(attempts.length)
  els.failureAttempts.innerHTML = attempts
    .map((attempt) => `<li><span class="failure-attempt-layout">${escapeHtml(attempt.layout || `尝试 ${attempt.index}`)}</span><span class="failure-attempt-message">${escapeHtml(attempt.message || '')}</span></li>`)
    .join('')
  els.failureHint.textContent = failure.hint || ''
  els.failureHint.hidden = !failure.hint
  switchTab('diag')
}

async function physical() {
  if (state.busy) return
  clearBuildFailure()
  setBusy(true, '物理构建中…（可能需要数分钟）')
  try {
    const layout = els.physicalLayout ? els.physicalLayout.value : 'auto'
    const payload = { ...projectPayload(), save: true }
    if (layout && layout !== 'auto') payload.layout = layout
    const result = await api('/api/physical', payload)
    renderDiagnostics(result.diags || [])
    renderStats(result.stats, result.physical)
    state.lastStats = result.stats
    if (!result.ok) {
      setStatus('err', '物理构建失败')
      renderBuildFailure(result.failure, result.error)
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

function renderDotMatrixFont(font) {
  if (!els.dotMatrixFont) return
  if (!font) {
    els.dotMatrixFont.hidden = true
    els.dotMatrixFont.innerHTML = ''
    return
  }
  const header = `<div class="font-page-title"><strong>${escapeHtml(font.name)}</strong> · ${font.chars} 字符 · 6 位索引 [${(font.encoded || []).join(', ')}] · ${font.pageCount} 页</div>`
  const pages = (font.pages || []).map((page) => `
    <div class="font-page">
      <div class="font-page-title">第 ${page.page}/${page.pageCount} 页 · "${escapeHtml(page.text)}"</div>
      <pre>${escapeHtml(page.ascii)}</pre>
    </div>`).join('')
  els.dotMatrixFont.innerHTML = header + pages
  els.dotMatrixFont.hidden = false
}

function renderDotMatrixStats(info, saved, font) {
  if (!info) return
  const rows = [
    ['类型', 'P3 点阵屏（帧缓冲 + 扫描显示控制器）'],
    ['阵列', `${info.rows} × ${info.cols}（${escapeHtml(info.dim)}）`],
    ['物理尺寸', `${info.dimensions[0]} × ${info.dimensions[1]} × ${info.dimensions[2]}`],
    ['方块总数', String(info.blocks)],
    ['网络数', String(info.nets)],
    ['输入端口', `${info.inputs} 个拉杆位`],
    ['红石灯', `${info.lamps} 盏`],
    ['每步 tick', String(info.ticksPerStep)],
    ['构建用时', `${info.elapsedMs} ms`],
  ]
  if (font) {
    rows.push(['字库', `${escapeHtml(font.name)}（${font.chars} 字符，ASCII 0x20–0x5F）`])
    rows.push(['文本', `<code>${escapeHtml(font.text)}</code>（6 位索引 [${(font.encoded || []).join(', ')}]）`])
    rows.push(['文本页', `${font.pageCount} 页 · 每页 ${font.cellsPerPage} 字`])
  }
  if (saved) {
    rows.push(['导出 .schem', `<code>${escapeHtml(saved.schematic)}</code>`])
    rows.push(['导出 .litematic', `<code>${escapeHtml(saved.litematic)}</code>`])
    rows.push(['导出 spec', `<code>${escapeHtml(saved.spec)}</code>`])
  }
  els.stats.innerHTML = rows
    .map(([key, value]) => `<dt>${key}</dt><dd>${value}</dd>`)
    .join('')
  renderDotMatrixFont(font)
  els.moduleLabel.textContent = `点阵屏 ${info.dim} · ${info.blocks} 方块`
}

async function dotMatrix() {
  if (state.busy) return
  clearBuildFailure()
  const size = Number(els.dotMatrixSize ? els.dotMatrixSize.value : 4) || 4
  const text = (els.dotMatrixText ? els.dotMatrixText.value : '').trim()
  setBusy(true, `点阵屏 ${size}×${size} 构建中…`)
  try {
    const payload = { size, save: true }
    if (text) payload.text = text
    const result = await api('/api/dot_matrix', payload)
    if (!result.ok) {
      setStatus('err', '点阵屏构建失败')
      renderDiagnostics([{
        level: 'error',
        code: 'DOT_MATRIX',
        message: result.error || '点阵屏构建失败',
      }])
      switchTab('diag')
      toast(result.error || '点阵屏构建失败')
      return
    }
    renderDiagnostics([])
    renderDotMatrixStats(result.dotMatrix, result.saved, result.font)
    renderPortMap(result.ports)
    switchTab('preview')
    setupPreview(result)
    const elapsed = result.dotMatrix.elapsedMs ?? 0
    setStatus('ok', `点阵屏完成 · ${result.dotMatrix.dim} · ${elapsed} ms`)
    if (result.saved) {
      toast(`已导出 ${result.saved.schematic}、${result.saved.litematic} 与 ${result.saved.spec}`)
    } else if (result.saveError) {
      toast(result.saveError)
    }
  } catch (error) {
    setStatus('err', '请求失败')
    toast(error.message)
  } finally {
    setBusy(false)
  }
}

async function save(asPath = false) {
  if (state.busy) return
  syncEditorToFile()
  const typed = els.saveName.value.trim()
  const path = asPath ? typed : (state.active || typed)
  if (!path) {
    toast('先填写保存路径')
    return
  }
  const file = state.files.get(state.active)
  const source = file ? file.source : els.code.value
  try {
    const result = await api('/api/save', { path, source })
    const savedPath = result.path
    const previous = state.active
    if (savedPath !== previous) {
      if (previous && state.files.has(previous)) state.files.delete(previous)
      state.files.set(savedPath, { source, dirty: false })
      state.open = state.open.map((open) => (open === previous ? savedPath : open))
      if (!state.open.includes(savedPath)) state.open.push(savedPath)
      state.active = savedPath
    } else if (file) {
      file.dirty = false
    }
    state.dirty = false
    els.dirty.hidden = true
    els.fileLabel.textContent = savedPath
    els.saveName.value = savedPath
    state.currentExample = savedPath.startsWith('examples/')
      ? savedPath.slice('examples/'.length, -'.rf'.length)
      : ''
    renderTabs()
    renderProjectFiles()
    toast(`已保存到 ${savedPath}`)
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
    loc.textContent = diag.file
      ? `${diag.file}:${diag.line || 1}:${diag.col || 1}`
      : (diag.line ? `${diag.line}:${diag.col || 1}` : '—')
    loc.title = loc.textContent
    const code = document.createElement('span')
    code.className = 'diag-code'
    code.textContent = diag.code
    const message = document.createElement('span')
    message.className = 'diag-msg'
    message.textContent = diag.message
    item.append(loc, code, message)
    if (diag.line) {
      item.addEventListener('click', () => openDiagnostic(diag))
    }
    els.diagnostics.appendChild(item)
  }
}

function openDiagnostic(diag) {
  if (diag.file && diag.file !== state.active && state.files.has(diag.file)) {
    openFile(diag.file)
  }
  if (diag.line) jumpTo(diag.line, diag.col || 1)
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

function moduleListHtml(modules) {
  if (!modules || !modules.length) return '<span class="muted">无</span>'
  return `<span class="chips">${modules.map((module) => {
    const file = module.file
      ? ` <span class="muted">${escapeHtml(module.file)}</span>`
      : ''
    return `<span class="chip">${escapeHtml(module.name)}${file}</span>`
  }).join('')}</span>`
}

function renderTopModules(modules) {
  if (!els.topModules) return
  els.topModules.innerHTML = ''
  for (const module of modules || []) {
    const option = document.createElement('option')
    option.value = module.name
    if (module.file) option.label = module.file
    els.topModules.appendChild(option)
  }
}

function renderStats(stats, physicalInfo) {
  if (!stats) return
  renderTopModules(stats.modules)
  const rows = [
    ['模块', `<code>${escapeHtml(stats.module || '—')}</code>`],
    ['工程', `${stats.files || 0} 个文件 / ${(stats.modules || []).length} 个模块`],
    ['模块表', moduleListHtml(stats.modules)],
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
    if (physical.layout) rows.push(['布局策略', layoutLabel(physical.layout)])
    if (physical.saved) rows.push(['导出文件', `<code>${escapeHtml(physical.saved)}</code>`])
  }
  els.stats.innerHTML = rows
    .map(([key, value]) => `<dt>${key}</dt><dd>${value}</dd>`)
    .join('')
  if (els.dotMatrixFont) {
    els.dotMatrixFont.hidden = true
    els.dotMatrixFont.innerHTML = ''
  }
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
    ? '时序设计请用「波形」标签页，逐拍给激励并查看输出。'
    : '输入值按端口宽度解释，bit 0 在最低位。'
  renderWaveStimulus(inputs)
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
      ...projectPayload(),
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
      const key = port.key || `${port.name}[${port.bit}]`
      html += `<li><code>${escapeHtml(key)}</code>` +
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
  state.size =
    (result.physical && result.physical.size) ||
    (result.dotMatrix && result.dotMatrix.dimensions) ||
    [0, 0, 0]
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

/* ── 波形面板 ───────────────────────────────────────────── */

function renderWaveStimulus(inputs) {
  if (!els.waveStimulus) return
  const ports = (inputs || []).filter(
    (port) => port.name !== 'clk' && port.name !== 'clock',
  )
  const signature = ports.map((port) => `${port.name}:${port.width}`).join('|')
  if (signature === state.waveSignature) return
  state.waveSignature = signature
  els.waveStimulus.innerHTML = ''
  if (!ports.length) {
    els.waveStimulus.innerHTML = '<p class="muted">当前设计没有可驱动的输入端口。</p>'
    return
  }
  for (const port of ports) {
    const row = document.createElement('div')
    row.className = 'wave-stim-row'
    const label = document.createElement('label')
    label.textContent =
      port.width > 1 ? `${port.name}[${port.width - 1}:0]` : port.name
    label.title = label.textContent
    const input = document.createElement('input')
    input.dataset.name = port.name
    input.spellcheck = false
    input.placeholder = '0,1,0,1 …'
    input.value = defaultWaveValues(port.name, port.width)
    row.append(label, input)
    els.waveStimulus.appendChild(row)
  }
}

function waveTicks() {
  const raw = Number(els.waveTicks.value) || 8
  return Math.min(256, Math.max(1, Math.trunc(raw)))
}

function defaultWaveValues(name, width) {
  const ticks = waveTicks()
  const values = Array(ticks).fill(0)
  if (/^(rst|reset)_n$/i.test(name)) {
    for (let i = 1; i < ticks; i++) values[i] = 1
  }
  if (width > 1) return values.join(',')
  return values.join(',')
}

function parseStimulusToken(token) {
  const text = token.trim()
  if (!text) return null
  if (/^0b[01]+$/i.test(text)) return parseInt(text.slice(2), 2)
  if (/^0x[0-9a-f]+$/i.test(text)) return parseInt(text.slice(2), 16)
  const value = Number(text)
  return Number.isFinite(value) ? Math.max(0, Math.trunc(value)) : 0
}

function readWaveStimulus() {
  const values = {}
  if (!els.waveStimulus) return values
  els.waveStimulus.querySelectorAll('input[data-name]').forEach((input) => {
    values[input.dataset.name] = input.value
      .split(/[\s,]+/)
      .map(parseStimulusToken)
      .filter((value) => value !== null)
  })
  return values
}

function zeroWave() {
  if (!els.waveStimulus) return
  els.waveStimulus.querySelectorAll('input[data-name]').forEach((input) => {
    input.value = '0'
  })
}

async function runWave() {
  if (state.busy) return
  if (!state.lastStats) {
    toast('先编译一次再运行波形')
    return
  }
  setBusy(true, '波形仿真中…')
  try {
    const ticks = waveTicks()
    els.waveTicks.value = String(ticks)
    const result = await api('/api/wave', {
      ...projectPayload(),
      ticks,
      stimulus: readWaveStimulus(),
    })
    renderDiagnostics(result.diags || [])
    renderStats(result.stats)
    renderWaveStimulus(result.stats && result.stats.inputs)
    if (!result.ok) {
      setStatus('err', '波形仿真失败')
      switchTab('diag')
      els.waveNote.textContent = '波形仿真失败，请查看诊断。'
      return
    }
    state.lastWave = result
    drawWave(result)
    switchTab('wave')
    const elapsed = result.elapsedMs ?? 0
    els.waveNote.textContent =
      `${result.sequential ? '时序' : '组合'} · ${(result.ticks || []).length} 拍` +
      (result.clock ? ` · 时钟 ${result.clock} 自动翻转` : '') +
      ` · ${elapsed} ms`
    setStatus('ok', '波形完成')
  } catch (error) {
    setStatus('err', '请求失败')
    toast(error.message)
  } finally {
    setBusy(false)
  }
}

function drawWave(result) {
  const canvas = els.waveCanvas
  if (!canvas) return
  const ctx = canvas.getContext('2d')
  const W = canvas.width
  const H = canvas.height
  ctx.clearRect(0, 0, W, H)
  const ticks = result.ticks || []
  const rows = []
  for (const port of result.inputs || []) {
    rows.push({ name: port.name, width: port.width, kind: 'in' })
  }
  for (const port of result.outputs || []) {
    rows.push({ name: port.name, width: port.width, kind: 'out' })
  }
  if (!ticks.length || !rows.length) {
    ctx.fillStyle = '#7d8b9f'
    ctx.font = '12px "Segoe UI", "Microsoft YaHei", sans-serif'
    ctx.fillText('没有可绘制的波形。', 16, 32)
    return
  }

  const left = 82
  const top = 16
  const right = 12
  const bottom = 12
  const plotW = W - left - right
  const rowH = Math.max(18, (H - top - bottom) / rows.length)
  const step = plotW / ticks.length

  ctx.strokeStyle = 'rgba(255, 255, 255, .07)'
  ctx.lineWidth = 1
  for (let i = 0; i <= ticks.length; i++) {
    const x = left + i * step
    ctx.beginPath()
    ctx.moveTo(x, top)
    ctx.lineTo(x, H - bottom)
    ctx.stroke()
  }

  rows.forEach((row, index) => {
    const y0 = top + index * rowH
    const high = y0 + 4
    const low = y0 + rowH - 4
    const mid = (high + low) / 2
    const color = row.kind === 'in' ? '#58a6ff' : '#3fb950'

    ctx.fillStyle = color
    ctx.font = '11px ui-monospace, Consolas, monospace'
    ctx.textBaseline = 'middle'
    ctx.fillText(row.name.length > 10 ? row.name.slice(0, 10) : row.name, 6, mid)

    const values = ticks.map((frame) => {
      const bucket = row.kind === 'in' ? frame.inputs : frame.outputs
      const entry = bucket && bucket[row.name]
      return entry ? entry.value : 0
    })

    ctx.strokeStyle = color
    ctx.lineWidth = 2
    ctx.beginPath()
    if (row.width <= 1) {
      values.forEach((value, i) => {
        const x1 = left + i * step
        const x2 = x1 + step
        const y = value ? high : low
        if (i === 0) ctx.moveTo(x1, y)
        else ctx.lineTo(x1, y)
        ctx.lineTo(x2, y)
      })
    } else {
      const max = Math.max(1, Math.pow(2, Math.min(row.width, 16)) - 1)
      values.forEach((value, i) => {
        const x1 = left + i * step
        const x2 = x1 + step
        const y = low - (Math.min(value, max) / max) * (low - high)
        if (i === 0) ctx.moveTo(x1, y)
        else ctx.lineTo(x1, y)
        ctx.lineTo(x2, y)
      })
    }
    ctx.stroke()

    if (row.width > 1 && step >= 22) {
      ctx.fillStyle = '#8b98ab'
      ctx.font = '9px ui-monospace, Consolas, monospace'
      values.forEach((value, i) => {
        ctx.fillText(value.toString(16), left + i * step + 3, high + 6)
      })
    }

    ctx.strokeStyle = 'rgba(255, 255, 255, .045)'
    ctx.lineWidth = 1
    ctx.beginPath()
    ctx.moveTo(0, y0 + rowH)
    ctx.lineTo(W, y0 + rowH)
    ctx.stroke()
  })
}

/* ── 积木编辑器 ─────────────────────────────────────────── */

const BLOCK_TYPES = {
  input: { label: '输入', inputs: 0, outputs: 1 },
  output: { label: '输出', inputs: 1, outputs: 0 },
  and: { label: 'AND', inputs: 2, outputs: 1 },
  or: { label: 'OR', inputs: 2, outputs: 1 },
  xor: { label: 'XOR', inputs: 2, outputs: 1 },
  not: { label: 'NOT', inputs: 1, outputs: 1 },
}

const BLOCK_STORE = 'redforge.blocks.v1'

const blockState = {
  blocks: [],
  seq: 1,
  pending: null,
  drag: null,
}

function blockById(id) {
  return blockState.blocks.find((block) => block.id === id) || null
}

function nextBlockName(type) {
  const prefix = type === 'input' ? 'in' : 'out'
  const used = new Set(blockState.blocks.map((block) => block.name))
  let n = 1
  while (used.has(`${prefix}${n}`)) n++
  return `${prefix}${n}`
}

function loadBlocks() {
  try {
    const raw = localStorage.getItem(BLOCK_STORE)
    if (!raw) return
    const data = JSON.parse(raw)
    if (!data || !Array.isArray(data.blocks)) return
    blockState.blocks = data.blocks
      .filter((block) => block && typeof block.id === 'string' && BLOCK_TYPES[block.type])
      .map((block) => {
        const arity = BLOCK_TYPES[block.type].inputs
        const inputs = Array.isArray(block.inputs) ? block.inputs.slice(0, arity) : []
        while (inputs.length < arity) inputs.push(null)
        return {
          id: block.id,
          type: block.type,
          x: Number(block.x) || 0,
          y: Number(block.y) || 0,
          name: typeof block.name === 'string' ? block.name : '',
          inputs,
        }
      })
    blockState.seq = Number(data.seq) || blockState.blocks.length + 1
  } catch {
    blockState.blocks = []
  }
}

function saveBlocks() {
  try {
    localStorage.setItem(
      BLOCK_STORE,
      JSON.stringify({ blocks: blockState.blocks, seq: blockState.seq }),
    )
  } catch {
    /* localStorage 被禁用时忽略，积木仍可在当前页面使用 */
  }
}

function updateBlockHint(text) {
  if (els.blockHint) els.blockHint.textContent = text
}

function addBlock(type) {
  const def = BLOCK_TYPES[type]
  if (!def) return
  const count = blockState.blocks.length
  const block = {
    id: `b${blockState.seq++}`,
    type,
    x: 40 + (count % 6) * 190,
    y: 40 + Math.floor(count / 6) * 140,
    name: type === 'input' || type === 'output' ? nextBlockName(type) : '',
    inputs: Array(def.inputs).fill(null),
  }
  blockState.blocks.push(block)
  blockState.pending = null
  saveBlocks()
  renderBlocks()
  updateBlockHint(`已添加 ${def.label}。拖动标题移动，点输出口再点输入口连线。`)
}

function renderBlocks() {
  if (!els.blockCanvas) return
  els.blockCanvas.querySelectorAll('.block').forEach((el) => el.remove())
  if (els.blockEmpty) els.blockEmpty.hidden = blockState.blocks.length > 0
  for (const block of blockState.blocks) {
    els.blockCanvas.appendChild(blockElement(block))
  }
  drawBlockWires()
}

function blockElement(block) {
  const def = BLOCK_TYPES[block.type]
  const el = document.createElement('div')
  el.className = `block block-type-${block.type}`
  el.dataset.id = block.id
  el.style.left = `${block.x}px`
  el.style.top = `${block.y}px`

  const title = document.createElement('div')
  title.className = 'block-title'
  title.title = '拖动移动；双击输入/输出积木可改名'
  const name = document.createElement('span')
  name.className = 'block-name'
  name.textContent = def.label + (block.name ? ` · ${block.name}` : '')
  title.appendChild(name)

  const del = document.createElement('button')
  del.type = 'button'
  del.className = 'block-del'
  del.textContent = '×'
  del.title = '删除积木'
  del.addEventListener('pointerdown', (event) => event.stopPropagation())
  del.addEventListener('click', (event) => {
    event.stopPropagation()
    removeBlock(block.id)
  })
  title.appendChild(del)

  title.addEventListener('pointerdown', (event) => startBlockDrag(event, block))
  title.addEventListener('dblclick', () => renameBlock(block))
  el.appendChild(title)

  const ports = document.createElement('div')
  ports.className = 'block-ports'

  const ins = document.createElement('div')
  ins.className = 'ports-in'
  for (let i = 0; i < def.inputs; i++) {
    const port = document.createElement('div')
    port.className = 'port in'
    port.dataset.role = 'in'
    port.dataset.index = String(i)
    const dot = document.createElement('span')
    dot.className = 'dot'
    const label = document.createElement('span')
    label.textContent = def.inputs === 1 ? 'IN' : (i === 0 ? 'A' : 'B')
    port.append(dot, label)
    const source = blockById(block.inputs[i])
    port.title = source ? `来自 ${source.name || BLOCK_TYPES[source.type].label}` : '未连接'
    port.addEventListener('click', (event) => {
      event.stopPropagation()
      connectInput(block.id, i)
    })
    ins.appendChild(port)
  }
  ports.appendChild(ins)

  const outs = document.createElement('div')
  outs.className = 'ports-out'
  if (def.outputs) {
    const port = document.createElement('div')
    port.className = `port out${blockState.pending === block.id ? ' pending' : ''}`
    port.dataset.role = 'out'
    const label = document.createElement('span')
    label.textContent = 'OUT'
    const dot = document.createElement('span')
    dot.className = 'dot'
    port.append(label, dot)
    port.title = '点击后，再点目标输入口连线'
    port.addEventListener('click', (event) => {
      event.stopPropagation()
      togglePending(block.id)
    })
    outs.appendChild(port)
  }
  ports.appendChild(outs)
  el.appendChild(ports)
  return el
}

function startBlockDrag(event, block) {
  if (event.button !== 0) return
  event.preventDefault()
  blockState.drag = {
    id: block.id,
    startX: event.clientX,
    startY: event.clientY,
    originX: block.x,
    originY: block.y,
  }
}

function onBlockPointerMove(event) {
  const drag = blockState.drag
  if (!drag) return
  const block = blockById(drag.id)
  if (!block) return
  block.x = Math.max(0, drag.originX + event.clientX - drag.startX)
  block.y = Math.max(0, drag.originY + event.clientY - drag.startY)
  const el = els.blockCanvas.querySelector(`.block[data-id="${block.id}"]`)
  if (el) {
    el.style.left = `${block.x}px`
    el.style.top = `${block.y}px`
  }
  drawBlockWires()
}

function onBlockPointerUp() {
  if (!blockState.drag) return
  blockState.drag = null
  saveBlocks()
}

function removeBlock(id) {
  blockState.blocks = blockState.blocks.filter((block) => block.id !== id)
  for (const block of blockState.blocks) {
    block.inputs = block.inputs.map((src) => (src === id ? null : src))
  }
  if (blockState.pending === id) blockState.pending = null
  saveBlocks()
  renderBlocks()
  updateBlockHint('已删除积木。')
}

function renameBlock(block) {
  if (block.type !== 'input' && block.type !== 'output') {
    updateBlockHint('只有输入/输出积木需要改名。')
    return
  }
  const value = window.prompt('端口名（字母、数字、下划线）', block.name)
  if (!value) return
  const name = value
    .trim()
    .replace(/[^A-Za-z0-9_]/g, '_')
    .replace(/^([^A-Za-z_])/, 'p_$1')
  if (!name) return
  if (blockState.blocks.some((other) => other.id !== block.id && other.name === name)) {
    updateBlockHint(`端口名 ${name} 已被占用。`)
    return
  }
  block.name = name
  saveBlocks()
  renderBlocks()
}

function togglePending(id) {
  blockState.pending = blockState.pending === id ? null : id
  updatePendingClass()
  updateBlockHint(
    blockState.pending
      ? '已选中输出口，点目标输入口完成连线。'
      : '已取消连线。',
  )
}

function updatePendingClass() {
  if (!els.blockCanvas) return
  els.blockCanvas.querySelectorAll('.port.out').forEach((port) => {
    const block = port.closest('.block')
    port.classList.toggle(
      'pending',
      !!block && block.dataset.id === blockState.pending,
    )
  })
}

function connectInput(id, index) {
  if (!blockState.pending) {
    updateBlockHint('先点一个输出口，再点输入口。')
    return
  }
  if (blockState.pending === id) {
    updateBlockHint('不能把积木的输出接到自己的输入。')
    return
  }
  const source = blockById(blockState.pending)
  const target = blockById(id)
  if (!source || !target) return
  if (source.type === 'output') {
    updateBlockHint('输出积木没有输出口。')
    return
  }
  target.inputs[index] = source.id
  blockState.pending = null
  saveBlocks()
  renderBlocks()
  updateBlockHint('已连线。')
}

function outPortEl(id) {
  return els.blockCanvas.querySelector(`.block[data-id="${id}"] .port.out .dot`)
}

function inPortEl(id, index) {
  return els.blockCanvas.querySelector(
    `.block[data-id="${id}"] .port.in[data-index="${index}"] .dot`,
  )
}

function portPoint(el) {
  const rect = el.getBoundingClientRect()
  const canvas = els.blockCanvas
  const crect = canvas.getBoundingClientRect()
  return {
    x: rect.left - crect.left + canvas.scrollLeft + rect.width / 2,
    y: rect.top - crect.top + canvas.scrollTop + rect.height / 2,
  }
}

function drawBlockWires() {
  if (!els.blockWires || !els.blockCanvas) return
  const canvas = els.blockCanvas
  els.blockWires.setAttribute('width', String(Math.max(canvas.scrollWidth, 1200)))
  els.blockWires.setAttribute('height', String(Math.max(canvas.scrollHeight, 800)))
  els.blockWires.innerHTML = ''
  for (const block of blockState.blocks) {
    block.inputs.forEach((src, index) => {
      if (!src) return
      const fromEl = outPortEl(src)
      const toEl = inPortEl(block.id, index)
      if (!fromEl || !toEl) return
      const from = portPoint(fromEl)
      const to = portPoint(toEl)
      const dx = Math.max(40, Math.abs(to.x - from.x) * 0.5)
      const path = document.createElementNS('http://www.w3.org/2000/svg', 'path')
      path.setAttribute(
        'd',
        `M ${from.x} ${from.y} C ${from.x + dx} ${from.y}, ${to.x - dx} ${to.y}, ${to.x} ${to.y}`,
      )
      els.blockWires.appendChild(path)
    })
  }
}

function generateBlockCode(moduleName = 'blocks_top') {
  const inputs = blockState.blocks.filter((block) => block.type === 'input')
  const outputs = blockState.blocks.filter((block) => block.type === 'output')
  const gates = blockState.blocks.filter(
    (block) => block.type !== 'input' && block.type !== 'output',
  )
  if (!inputs.length) throw new Error('至少需要一个输入积木')
  if (!outputs.length) throw new Error('至少需要一个输出积木')

  const used = new Set()
  const nameOf = new Map()
  const unique = (raw, fallback) => {
    let base = (raw || fallback)
      .replace(/[^A-Za-z0-9_]/g, '_')
      .replace(/^([^A-Za-z_])/, 'n_$1')
    if (!base) base = fallback
    let name = base
    let n = 2
    while (used.has(name)) name = `${base}_${n++}`
    used.add(name)
    return name
  }

  for (const block of inputs) {
    block.name = unique(block.name, 'in')
    nameOf.set(block.id, block.name)
  }
  let gateIndex = 1
  for (const block of gates) {
    nameOf.set(block.id, unique(`g${gateIndex++}`, 'g'))
  }
  for (const block of outputs) {
    block.name = unique(block.name, 'out')
    nameOf.set(block.id, block.name)
  }

  for (const block of [...gates, ...outputs]) {
    block.inputs.forEach((src, index) => {
      if (!src) {
        const label = BLOCK_TYPES[block.type].label
        throw new Error(`${label} 积木的第 ${index + 1} 个输入没有连线`)
      }
      if (!nameOf.has(src)) throw new Error('连线指向了已删除的积木')
    })
  }

  const order = []
  const status = new Map()
  const visit = (block) => {
    if (!block || block.type === 'input') return
    const state = status.get(block.id)
    if (state === 'done') return
    if (state === 'visiting') throw new Error('积木连线形成了环，无法生成代码')
    status.set(block.id, 'visiting')
    for (const src of block.inputs) visit(blockById(src))
    status.set(block.id, 'done')
    order.push(block)
  }
  for (const block of [...gates, ...outputs]) visit(block)

  const lines = []
  for (const block of order) {
    const target = nameOf.get(block.id)
    if (block.type === 'output') {
      lines.push(`  assign ${target} = ${nameOf.get(block.inputs[0])};`)
      continue
    }
    const a = nameOf.get(block.inputs[0])
    if (block.type === 'not') {
      lines.push(`  assign ${target} = ~${a};`)
    } else {
      const b = nameOf.get(block.inputs[1])
      const op = block.type === 'and' ? '&' : block.type === 'or' ? '|' : '^'
      lines.push(`  assign ${target} = (${a} ${op} ${b});`)
    }
  }

  const decls = [
    ...inputs.map((block) => `  input  ${nameOf.get(block.id)},`),
    ...outputs.map(
      (block, i) =>
        `  output ${nameOf.get(block.id)}${i === outputs.length - 1 ? '' : ','}`,
    ),
  ]
  const wires = gates.map((block) => `  wire ${nameOf.get(block.id)};`)
  const header = `// 由 Studio 积木编辑器生成\nmodule ${moduleName} (\n${decls.join('\n')}\n) {`
  const wireBlock = wires.length ? `\n${wires.join('\n')}\n` : ''
  return `${header}${wireBlock}\n${lines.join('\n')}\n}\n`
}

function uniqueProjectPath(base) {
  let path = base
  let n = 2
  while (state.files.has(path)) {
    path = base.replace(/\.rf$/i, `_${n}.rf`)
    n++
  }
  return path
}

function projectModuleNames() {
  const names = new Set()
  for (const file of state.files.values()) {
    for (const match of file.source.matchAll(/\bmodule\s+([A-Za-z_][A-Za-z0-9_]*)/g)) {
      names.add(match[1])
    }
  }
  return names
}

function nextModuleName(base) {
  const used = projectModuleNames()
  let name = base || 'blocks_top'
  let n = 2
  while (used.has(name)) name = `${base}_${n++}`
  return name
}

function insertBlockCode() {
  try {
    const path = uniqueProjectPath('examples/blocks_top.rf')
    const stem = path.split('/').pop().replace(/\.rf$/i, '')
    const moduleName = nextModuleName(stem)
    const code = generateBlockCode(moduleName)
    saveBlocks()
    state.files.set(path, { source: code, dirty: true })
    openFile(path)
    markDirty()
    els.topName.value = moduleName
    closeBlockEditor()
    toast(`已生成 ${path}（顶层 ${moduleName}），按 Ctrl+S 写入磁盘`)
    compile()
  } catch (error) {
    updateBlockHint(error.message)
    toast(error.message)
  }
}

function openBlockEditor() {
  if (!els.blockOverlay) return
  els.blockOverlay.hidden = false
  renderBlocks()
  updateBlockHint(
    blockState.blocks.length
      ? '拖动标题移动积木；点输出口再点输入口连线。'
      : '从左侧添加积木开始。',
  )
  requestAnimationFrame(drawBlockWires)
}

function closeBlockEditor() {
  if (!els.blockOverlay) return
  els.blockOverlay.hidden = true
  blockState.pending = null
  blockState.drag = null
  saveBlocks()
}

function clearBlocks() {
  if (!blockState.blocks.length) return
  if (!window.confirm('清空所有积木？')) return
  blockState.blocks = []
  blockState.pending = null
  saveBlocks()
  renderBlocks()
  updateBlockHint('已清空。')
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
  if (name === 'wave' && state.lastWave) {
    requestAnimationFrame(() => drawWave(state.lastWave))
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
  if (els.dotMatrixBtn) els.dotMatrixBtn.addEventListener('click', dotMatrix)
  els.retryPhysical.addEventListener('click', physical)
  els.save.addEventListener('click', () => save(false))
  els.saveAs.addEventListener('click', () => save(true))
  els.refresh.addEventListener('click', () => {
    refreshProject().catch((error) => toast(error.message))
  })
  els.newFile.addEventListener('click', newProjectFile)
  els.blocksBtn.addEventListener('click', openBlockEditor)
  els.blocksClose.addEventListener('click', closeBlockEditor)
  els.blocksCode.addEventListener('click', insertBlockCode)
  els.blocksClear.addEventListener('click', clearBlocks)
  document.querySelectorAll('[data-block]').forEach((button) => {
    button.addEventListener('click', () => addBlock(button.dataset.block))
  })
  els.blockCanvas.addEventListener('click', (event) => {
    if (event.target === els.blockCanvas || event.target === els.blockWires) {
      blockState.pending = null
      updatePendingClass()
    }
  })
  document.addEventListener('pointermove', onBlockPointerMove)
  document.addEventListener('pointerup', onBlockPointerUp)
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && els.blockOverlay && !els.blockOverlay.hidden) {
      closeBlockEditor()
    }
  })
  els.eval.addEventListener('click', evalIo)
  els.waveRun.addEventListener('click', runWave)
  els.waveZero.addEventListener('click', zeroWave)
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
    if (els.blockOverlay && !els.blockOverlay.hidden) drawBlockWires()
  })
  window.addEventListener('beforeunload', (event) => {
    if (!anyDirty()) return
    event.preventDefault()
    event.returnValue = ''
  })

  document.querySelectorAll('.tabs button').forEach((button) => {
    button.addEventListener('click', () => switchTab(button.dataset.tab))
  })
}

async function init() {
  loadBlocks()
  bind()
  initLearn()
  try {
    await refreshProject()
  } catch (error) {
    toast(`加载工程失败：${error.message}`)
  }
  try {
    await refreshExamples()
  } catch (error) {
    toast(`加载示例失败：${error.message}`)
  }
  if (!state.active) setSource(STARTER, 'untitled.rf')
  await compile()
}

init()
