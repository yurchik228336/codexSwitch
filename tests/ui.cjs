const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const code = fs.readFileSync(__dirname+'/../ui/app.js','utf8').trimEnd();
const ui = {document: {getElementById(){return {}}},window:{}};
vm.runInNewContext(code.replace(/init\(\);$/,''),ui);

test('Only the first email survives paste',()=>{
  const email='person@example.org';
  for(const entry of [email,email+' | ignored | ignored',email+'----ignored----ignored----ignored',email+'\nsecond@example.test']){
    assert.equal(ui.address(entry),email);
  }
  assert.equal(ui.address('invalid | other@example.org'),'');
  assert.equal(ui.address('<button>@example.org'),'');
});
test('Countdown, windows and remaining capacity',()=>{
  assert.equal(ui.duration(62),'1 мин 02 с');
  assert.equal(ui.duration(86399),'23 ч 59 мин');
  assert.equal(ui.duration(90060),'1 д 1 ч 1 мин');
  assert.equal(ui.period(300),'5 часов');
  assert.equal(ui.period(10080),'Неделя');
  assert.match(ui.limit({usedPercent:72,windowDurationMins:300},0),/28%/);
  assert.match(ui.limit({usedPercent:72,resetsAt:1},0),/—/);
});
test('Login URL stays in the dialog and is copied only on request',()=>{
  const field={value:'',focus(){},select(){this.selected=true}};
  const dialog={open:true,replaceChildren(){this.innerHTML=''},close(){this.open=false}};
  const hint={},timer={dataset:{}};
  const nodes={dialog,loginLink:field,loginTimer:timer,linkHint:hint};
  const commands=[];
  const ctx={
    document:{
      getElementById:id=>nodes[id],
      querySelectorAll:()=>[],
      execCommand:name=>{commands.push(name);return true}
    },
    window:{ipc:{postMessage:msg=>commands.push(JSON.parse(msg).op)}}
  };
  vm.runInNewContext(code.replace(/init\(\);$/,"busy='add';"),ctx);
  const url='https://auth.openai.com/oauth/authorize?example=1&test=%2B';
  const event={event:'loginLink',url,deadline:Math.floor(Date.now()/1000)+300};
  ctx.window.deliver(event);
  assert.equal(field.value,url);
  assert.ok(!dialog.innerHTML.includes(url));
  assert.deepEqual(commands,[]);
  ctx.dispatch('copyLink');
  assert.equal(field.selected,true);
  assert.deepEqual(commands,['copy']);
  assert.match(hint.textContent,/скопирована/);
  ctx.document.execCommand=()=>false;
  ctx.dispatch('copyLink');
  assert.match(hint.textContent,/Ctrl\+C/);
  ctx.dispatch('cancel');
  ctx.window.deliver(event);
  assert.equal(field.value,'');
  assert.deepEqual(commands,['copy','cancel']);
});
test('Switch preempts a refresh, uses the selected account and shows the shutdown steps',()=>{
  const dialog={open:true,showModal(){this.open=true},close(){this.open=false}};
  const nodes={dialog,menu:{hidden:true},warning:{hidden:true},launch:{checked:true}};
  const sent=[];
  const ctx={
    document:{getElementById:id=>nodes[id],querySelector:()=>({})},
    window:{ipc:{postMessage:msg=>sent.push(JSON.parse(msg))}}
  };
  vm.runInNewContext(code.replace(/init\(\);$/, `
    render=()=>{};updateHeader=()=>{};busy="refresh";
    activeRow={slot:"p-2",key:"test",email:"sample@example.org"};
  `),ctx);
  ctx.dispatch('switch');
  assert.match(dialog.innerHTML,/автоматически закроет/);
  assert.equal(sent.length,0);
  ctx.dispatch('activate');
  assert.deepEqual(sent,[{op:'cancel'}]);
  ctx.window.deliver({event:'state',rows:[],prefs:{aliases:{}},error:true,note:'Операция отменена.'});
  assert.deepEqual(sent[1],{op:'switch',slot:'p-2',key:'test',launch:true});
  for(const name of ['closing','waiting','checking']){
    ctx.window.deliver({event:name});
    assert.match(dialog.innerHTML,/data-act="cancel"/);
  }
  ctx.window.deliver({event:'switching'});
  assert.doesNotMatch(dialog.innerHTML,/data-act="cancel"/);
});

test('Opening the diagnostics log leaves refresh and unsaved settings intact and is hidden in demo',()=>{
  for(const previewData of [undefined,()=>({})]){
    const nodes={dialog:{open:true},minutes:{}};
    const sent=[];
    const ctx={
      document:{getElementById:id=>nodes[id]},
      window:{previewData,ipc:{postMessage:msg=>sent.push(JSON.parse(msg))}}
    };
    vm.runInNewContext(code.replace(/init\(\);$/,"busy='refresh';rows=[{error:'os error 5'}];"),ctx);
    ctx.dispatch('settings');
    assert.equal(nodes.dialog.innerHTML.includes('data-act="openLog"'),!previewData);
    nodes.minutes.value=30;
    ctx.dispatch('openLog');
    assert.deepEqual(sent,previewData?[]:[{op:'openLog'}]);
    assert.equal(nodes.minutes.value,30);
    assert.ok(vm.runInNewContext("busy==='refresh' && prefs.interval===5 && !queued",ctx));
  }
});
test('Quiet hours support midnight and reject incomplete times',()=>{
  for(const time of [0,1,480,1320,1439])assert.equal(ui.minutesOfDay(ui.timeValue(time)),time);
  for(const time of ['', '24:00', '11:60', '9:'])assert.equal(ui.minutesOfDay(time),null);
});
test('Imported text is escaped and masked in private mode',()=>{
  const pending={};
  const ctx={document:{getElementById:()=>pending},window:{}};
  vm.runInNewContext(code.replace(/init\(\);$/, `
    prefs.pending=[{alias:'<em>Sample</em>',workspace:'A & B',email:'n@example.org',key:'aaaaaaaaaaaaaaaa'}];
    renderPending();
  `),ctx);
  assert.match(pending.innerHTML,/&lt;em&gt;Sample/);
  assert.match(pending.innerHTML,/A &amp; B/);
  assert.doesNotMatch(pending.innerHTML,/<em>/);
  vm.runInNewContext('prefs.privacy=true;renderPending()',ctx);
  assert.doesNotMatch(pending.innerHTML,/Sample|example.org|A &amp; B/);
});
test('A scheduled notice preserves the active dialog and manual refresh setting',()=>{
  const ctx={window:{},document:{getElementById:()=>({})}};
  vm.runInNewContext(code.replace(/init\(\);$/, "busy='add';prefs.interval=0;"),ctx);
  ctx.window.deliver({event:'notice',refresh:true});
  assert.equal(vm.runInNewContext('resumeRefresh',ctx),0);
  vm.runInNewContext('prefs.interval=5',ctx);
  ctx.window.deliver({event:'notice',refresh:true});
  assert.ok(vm.runInNewContext("resumeRefresh>=now() && busy==='add'",ctx));
});
