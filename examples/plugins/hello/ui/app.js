(function () {
  const pluginId = 'com.example.hello';
  const out = document.getElementById('output');
  let seq = 0;
  const pending = new Map();

  function show(value) {
    out.textContent = typeof value === 'string' ? value : JSON.stringify(value, null, 2);
  }

  function rpc(method, payload, hostId) {
    return new Promise((resolve, reject) => {
      const requestId = `req-${++seq}-${Date.now()}`;
      pending.set(requestId, { resolve, reject });
      parent.postMessage({
        source: 'rspanel-plugin',
        pluginId,
        requestId,
        kind: 'rpc',
        method,
        payload,
        host_id: hostId,
      }, '*');
    });
  }

  window.addEventListener('message', (event) => {
    const msg = event.data;
    if (!msg || msg.source !== 'rspanel-host' || msg.pluginId !== pluginId || msg.kind !== 'rpc-result') return;
    const entry = pending.get(msg.requestId);
    if (!entry) return;
    pending.delete(msg.requestId);
    if (msg.ok) entry.resolve(msg.result);
    else entry.reject(new Error(msg.error || 'plugin RPC failed'));
  });

  async function run(label, method, payload, hostId) {
    try {
      const res = await rpc(method, payload, hostId);
      show({ action: label, ...res });
    } catch (err) {
      show({ action: label, error: String(err.message || err) });
    }
  }

  document.getElementById('ping').onclick = () => run('ping', 'ping', {});
  document.getElementById('kv-set').onclick = () => run('kv.set', 'kv.set', {
    key: document.getElementById('kv-key').value,
    value: document.getElementById('kv-value').value,
  });
  document.getElementById('kv-get').onclick = () => run('kv.get', 'kv.get', {
    key: document.getElementById('kv-key').value,
  });
  document.getElementById('notify').onclick = () => run('notify', 'notify', {
    title: 'Hello Plugin',
    message: 'Notification from the example plugin UI',
  });
  document.getElementById('metrics').onclick = () => run('metrics', 'metrics', {}, 'local');

  parent.postMessage({
    source: 'rspanel-plugin',
    pluginId,
    requestId: `ready-${Date.now()}`,
    kind: 'ready',
  }, '*');
  show('ready');
})();
