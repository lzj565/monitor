"""Real Hub + Agent integration with controlled component/service fixtures, disposable Docker only."""
from concurrent.futures import ThreadPoolExecutor
from itertools import count
import grpc
import http.cookiejar, json, os, pathlib, re, socket, subprocess, tempfile, time, urllib.error, urllib.request
assert pathlib.Path('/.dockerenv').exists() and pathlib.Path('/tmp/components-disposable').exists()
root=pathlib.Path('/opt/monitor');assert not root.exists(), 'refusing existing installation'
(root/'config').mkdir(parents=True);pathlib.Path('/run/systemd/system').mkdir(parents=True,exist_ok=True);pathlib.Path('/etc/systemd/system').mkdir(exist_ok=True)
(root/'sing-box').write_text('#!/bin/sh\ncase "$1" in version) echo "sing-box fixture-v1" ;; esac\nexit 0\n');(root/'sing-box').chmod(0o755)
(root/'config/sb.json').write_text('{}')
pathlib.Path('/etc/systemd/system/sb.service').write_text('ExecStart=/opt/monitor/sing-box run -c /opt/monitor/config/sb.json\n')
pathlib.Path('/usr/bin/systemctl').write_text('''#!/bin/sh
case "$1" in
 is-active) test -f /opt/monitor/sing-box.running && { test "$2" = sb.service || { test "$2" = --quiet && test "$3" = sb.service; }; } ;;
 restart)
   if [ -f /opt/monitor/fail-next-restart ]; then
     rm /opt/monitor/fail-next-restart
     exit 1
   fi
   touch /opt/monitor/sing-box.running ;;
 *) exit 0 ;;
esac
''');pathlib.Path('/usr/bin/systemctl').chmod(0o755)
s=socket.socket();s.bind(('127.0.0.1',0));port=s.getsockname()[1];s.close();base=f'http://127.0.0.1:{port}'
client=urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
def request(path,body=None,method=None,headers=None,expected=200,opener=client):
 h={'content-type':'application/json','sec-fetch-site':'same-origin'}
 if method and method!='GET' and not path.endswith('/auth/login'):h['origin']='https://hub.example.com'
 h.update(headers or {})
 req=urllib.request.Request(base+path,data=json.dumps(body).encode() if body is not None else None,headers=h,method=method)
 try:r=opener.open(req,timeout=10)
 except urllib.error.HTTPError as e:r=e
 with r:
  data=r.read();assert r.status==expected,(path,r.status,data[:200])
  return json.loads(data) if data and r.headers.get('content-type','').startswith('application/json') else data.decode()
installer=pathlib.Path('/tmp/install.sh').read_text()
legacy=pathlib.Path('/etc/systemd/system/sing-box.service')
legacy.write_text('ExecStart=/opt/monitor/sing-box run -c /opt/monitor/config/sb.json\n')
ownership=installer.split('owns_singbox_service() {',1)[1].split('\n}',1)[0]
migration='if owns_singbox_service "$legacy_service_file"; then'+installer.split('if owns_singbox_service "$legacy_service_file"; then',1)[1].split('# The token lives',1)[0]
subprocess.run(['/bin/sh','-ec','''
 info() { :; }; fail() { exit 1; }; systemctl() { test "$*" = "disable --now sing-box.service"; }
 INIT=systemd
 SINGBOX_OPTION=--sing-box
 legacy_service_file=/etc/systemd/system/sing-box.service
 legacy_backup=/opt/monitor/sing-box.service.before-monitor
 owner_marker="ExecStart=/opt/monitor/sing-box run "
 ''' + 'owns_singbox_service() {' + ownership + '\n}\n' + migration],check=True)
assert not legacy.exists() and pathlib.Path('/etc/systemd/system/sb.service').exists()
helper=installer.split('# BEGIN component profile helpers')[1].split('# END component profile helpers')[0]
pathlib.Path('/tmp/component-helper.sh').write_text(helper)
# Serve a deterministic counter using the Agent's StatsService wire format.
samples = count(1)
def query_stats(_request, _context):
 name = b'inbound>>>proxy-1>>>traffic>>>uplink'
 stat = bytes((10, len(name))) + name + bytes((16, min(next(samples), 127)))
 return bytes((10, len(stat))) + stat

stats = grpc.server(ThreadPoolExecutor(max_workers=1))
stats.add_generic_rpc_handlers((grpc.method_handlers_generic_handler(
 'v2ray.core.app.stats.command.StatsService',
 {'QueryStats': grpc.unary_unary_rpc_method_handler(query_stats)},
),))
assert stats.add_insecure_port('127.0.0.1:9001') == 9001
stats.start()

with tempfile.TemporaryDirectory() as tmp:
 logpath=pathlib.Path(tmp)/'hub.log';agent=None;hub=None
 def start_hub():
  log=open(logpath,'a');p=subprocess.Popen(['/tmp/monitor-hub',f'127.0.0.1:{port}','--db',tmp+'/hub.db','--themes',tmp+'/themes'],stdout=log,stderr=log);log.close()
  for _ in range(150):
   try:request('/api/me');return p
   except OSError:time.sleep(.1)
  raise AssertionError('Hub did not start')
 try:
  hub=start_hub();password=re.search(r'Emergency password: (\S+)',logpath.read_text())[1];request('/api/auth/login',{'password':password},'POST')
  node=request('/api/nodes',{'name':'component-fixture'},'POST')['id'];token=request(f'/api/nodes/{node}/token')['token']
  initial=request(f'/api/nodes/{node}/components');assert initial['install']=={'singbox':False};assert all(c['checked_at'] is None for c in initial['components'])
  chosen={'singbox':True};saved=request(f'/api/nodes/{node}/components',chosen,'PUT');assert saved['install']==chosen and all(not c['installed'] for c in saved['components'])
  request('/api/agent/components',expected=401)
  assert request('/api/agent/components',headers={'authorization':'Bearer '+token})=='singbox=1\n'
  # Exercise the actual installer parser against this live authenticated HTTP endpoint.
  env=dict(os.environ,SERVER=base,TOKEN=token,TMP_DIR=tmp)
  shell='set -eu; info() { :; }; fail() { exit 1; }; . /tmp/component-helper.sh; load_component_profile; printf "%s" "$SINGBOX_OPTION"'
  result=subprocess.run(['/bin/sh','-c',shell],env=env,capture_output=True,text=True);assert result.returncode==0 and result.stdout=='--sing-box',result.stderr
  with open(tmp+'/agent.log','w') as agentlog:agent=subprocess.Popen(['/tmp/monitor-agent','--server',base,'--token',token],stdout=agentlog,stderr=agentlog)
  for _ in range(150):
   profile=request(f'/api/nodes/{node}/components')
   if all(c['checked_at'] is not None for c in profile['components']):break
   time.sleep(.1)
  else:raise AssertionError('component inventory did not arrive')
  state={c['component']:c for c in profile['components']}
  assert state['singbox']['installed'] and state['singbox']['managed'];assert state['singbox']['version']=='sing-box fixture-v1'
  assert set(state)=={'singbox'};assert profile['install']==chosen
  status_path=f'/api/nodes/{node}/singbox/config/status'
  def wait_for_sync(expected):
   for _ in range(300):
    result=request(status_path)
    if result['status']==expected:return result['versions']
    time.sleep(.1)
   raise AssertionError((expected, result))
  config_file=root/'config/sb.json'
  first={'name':'Snell fixture','protocol':'snell','address_type':'ipv4','address':'127.0.0.1',
         'port':24444,'enabled':True,'config':{'snell':{'psk_override':'fixture-first'}}}
  proxy=request(f'/api/nodes/{node}/proxies',first,'POST',expected=201)
  applied=wait_for_sync('applied')['applied_version']
  original=config_file.read_bytes()
  assert json.loads(original)['inbounds'][0]['psk']=='fixture-first'
  (root/'fail-next-restart').touch()
  first['config']['snell']['psk_override']='fixture-second'
  request(f'/api/proxies/{proxy["id"]}',first,'PUT')
  failed=wait_for_sync('failed')
  assert failed['applied_version']==applied and config_file.read_bytes()==original
  assert wait_for_sync('applied')['applied_version']!=applied
  assert json.loads(config_file.read_bytes())['inbounds'][0]['psk']=='fixture-second'
  for _ in range(200):
   traffic=request('/api/proxy-traffic/nodes')['items']
   if any(row['node_id']==node and row['uplink_bytes']>0 for row in traffic):break
   time.sleep(.1)
  else:raise AssertionError(('proxy traffic did not arrive', traffic))
  public=request('/api/nodes',opener=urllib.request.build_opener());assert 'components' not in json.dumps(public)
  agent.terminate();agent.wait(timeout=10);agent=None;hub.terminate();hub.wait(timeout=10);hub=start_hub()
  assert request(f'/api/nodes/{node}/components')['install']==chosen
  print('PASS: defaults, saved choices independent of observed files, live installer parser, optional sing-box, real Agent inventory, public isolation and Hub restart persistence')
 finally:
  stats.stop(0).wait()
  if agent is not None:agent.terminate();agent.wait(timeout=10)
  if hub is not None:hub.terminate();hub.wait(timeout=10)
