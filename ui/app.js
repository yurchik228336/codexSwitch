'use strict';
const $=id=>document.getElementById(id);
const esc=value=>String(value??'').replace(/[<>&"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const glyphs={
  plus:'M12 5v14M5 12h14',arrow:'M6 18 18 6M7 6h11v11',
  refresh:'M20 6v5h-5M4 18v-5h5M4 9a8 8 0 0 1 14-3l2 5M20 15a8 8 0 0 1-14 3l-2-5',
  eye:'M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0',
  off:'M3 3l18 18M10 5q7-1 12 7l-3 4M6 6Q3 8 2 12q5 9 14 6M10 10q-2 5 4 4',
  settings:'M9.7 3 10 2h4l.8 2.6 2 .9 2.6-.9 2 3.5-1.9 2 .1 3.5 1.8 2-2 3.5-2.8-.6-1.9 1.1L14 22h-4l-.8-2.5L7 18.3l-2.6.7-2-3.5 2-2v-3L2.5 8.3l2-3.5 2.6.7 2-1ZM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0',
  clock:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M12 7v5l3 2',
  calendar:'M5 5h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V7q0-2 2-2M3 10h18M8 3v4m8-4v4',
  search:'M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0M16 16l5 5',
  swap:'M3 7h17l-4-4M21 17H4l4 4',
  sort:'M8 5h13M8 10h9M8 15h5M4 4v16l-2-2m2 2 2-2',
  more:'M5 12h.01M12 12h.01M19 12h.01',
  edit:'M3 21l5-1 13-13-4-4L4 16ZM14 6l4 4',
  remove:'M10 4H4v16h6M9 12h12l-4-4m4 4-4 4',
  user:'M16 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0M3 21c0-9 18-9 18 0',
  chart:'M4 19V9m8 10V4m8 15v-7',
  copy:'M9 9h12v12H9zM5 15H3V3h12v2',
  timer:'M20 13a8 8 0 1 1-16 0 8 8 0 0 1 16 0M12 13l3-3M10 2h4m-2 0v3M18 7l2-2',
};
function icon(name,size=17,cls=''){
  return '<svg aria-hidden="true" class="'+cls+'" width="'+size+'" height="'+size+'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="'+(name==='more'?3.5:1.75)+'" stroke-linecap="round" stroke-linejoin="round"><path d="'+glyphs[name]+'"/></svg>';
}
function address(line){
  const first=line.trim().split(/\r?\n/,1)[0].split(/\||----/,1)[0].trim();
  return /^[^\s<>|@]{1,64}@[a-z\d.-]+\.[a-z]{2,63}$/i.test(first)&&first.length<=254?first:'';
}
function duration(sec){
  if(sec<=0)return 'Срок сброса наступил';
  const d=Math.floor(sec/86400),h=Math.floor(sec/3600)%24,m=Math.floor(sec/60)%60;
  if(d)return d+' д '+h+' ч '+m+' мин';
  if(h)return h+' ч '+String(m).padStart(2,'0')+' мин';
  return m+' мин '+String(Math.floor(sec%60)).padStart(2,'0')+' с';
}
function period(t,i){
  if(t===10080)return 'Неделя';
  if(t===300)return '5 часов';
  if(!t)return i?'Доп. лимит':'Лимит';
  return t%1440===0?t/1440+' дн.':t%60===0?t/60+' ч':t+' мин';
}
const now=()=>Math.floor(Date.now()/1000);
const tm=(t,day=false)=>new Date(t*1000).toLocaleString('ru-RU',{...(day?{day:'numeric',month:'short'}:{}),hour:'2-digit',minute:'2-digit'});
const remains=w=>Math.max(0,Math.min(100,100-w.usedPercent));
const expired=w=>w.resetsAt&&w.resetsAt<=now();
const preview=!!window.previewData;
let rows=[],prefs={aliases:{},privacy:false,interval:5},busy='',activeRow=null,last=0,toastTimer,ready=false,expected='',autoTime=0;
let queued=null,mainPending=false,resumeRefresh=0;
const dialog=$('dialog');
const alias=r=>prefs.aliases[r.key]||'';
function label(r){
  if(prefs.privacy)return 'Аккаунт '+(rows.indexOf(r)+1);
  return alias(r)||r.email||r.workspace||'Аккаунт '+(rows.indexOf(r)+1);
}
function showToast(s){
  clearTimeout(toastTimer);
  $('toast').hidden=!s;
  $('toast').textContent=s;
  toastTimer=setTimeout(()=>$('toast').hidden=true,3600);
}
function button(act,txt,cls='border',pic=''){
  return '<button data-act="'+act+'" class="'+cls+'">'+(pic?icon(pic):'')+esc(txt)+'</button>';
}
const dots='<button class="icon" data-act="menu" title="Другие действия" aria-label="Другие действия">'+icon('more',20)+'</button>';
function modal(title,content,actions,graphic=''){
  dialog.innerHTML=(graphic?'<div class="bigicon">'+icon(graphic,24,busy?'spin':'')+'</div>':'')+'<h2>'+esc(title)+'</h2>'+content+
    '<div class="dialogButtons">'+actions+'</div>';
  if(!dialog.open)dialog.showModal();
}
const closeBtn=button('close','Отмена','');
const cancelBtn=button('cancel','Отменить');
function updateHeader(){
  $('refresh').disabled=!!busy;
  document.body.classList.toggle('busy',!!busy&&busy!=='refresh');
  $('count').textContent=ready?rows.length:'…';
  $('last').textContent=busy==='refresh'?'Получаем лимиты…':last?'Обновлено в '+tm(last):'';
  const vis=prefs.privacy?'Показать адреса':'Скрыть адреса';
  $('privacy').title=vis;
  $('privacy').setAttribute('aria-label',vis);
  $('privacy').innerHTML=icon(prefs.privacy?'off':'eye',19);
  const minutes=prefs.interval??5;
  $('interval').innerHTML=icon('refresh',14)+(minutes?'Автообновление · '+minutes+' мин':'Автообновление выключено');
  const error=!$('warning').hidden||rows.some(r=>r.error);
  const status=busy?'Запрос к Codex…':error?'Некоторые данные недоступны':!rows.length?'Нет подключённых аккаунтов':preview?'Демонстрационные данные':'Подключено к Codex';
  $('status').innerHTML='<span class="dot '+(!busy&&!error&&rows.length?'online':'')+'"></span>'+status;
}
function person(r){
  const name=label(r);
  const tokens=name.split('@')[0].split(/[\s._-]+/).filter(Boolean);
  const initials=prefs.privacy?String(rows.indexOf(r)+1):tokens.slice(0,2).map(s=>Array.from(s)[0]).join('').toUpperCase().slice(0,3);
  const color=['#80caee','#bca0ff','#edb381','#90b7ff','#f49cc2','#c9de8e'][rows.indexOf(r)%6];
  const info=prefs.privacy?'':[(alias(r)?r.email:''),r.workspace!==name?r.workspace:''].filter(Boolean).join(' · ');
  let plan=r.plan&&r.plan!=='unknown'?r.plan[0].toUpperCase()+r.plan.slice(1):'';
  const active=r.slot==='main'?'<span class="pill active"><i class="dot"></i>Активен</span>':'';
  return '<div class="person"><div class="avatar" style="--ink:'+color+'">'+esc(initials)+'</div><div><div class="identity"><span class="who" title="'+esc(name)+'">'+esc(name)+'</span>'+active+'</div><div class="subline">'+
    (plan?'<span class="pill">'+esc(plan)+'</span>':'')+'<span class="ellipsis" title="'+esc(info)+'">'+esc(info||(!plan&&r.key?'ChatGPT':''))+'</span></div></div></div>';
}
function limit(w,i,big=false){
  const pct=remains(w),over=expired(w);
  const color=over?'#959faa':pct<=10?'#ff8b89':pct<=35?'#f2ba69':'var(--mint)';
  const left=over?'—':Number(pct.toFixed(1))+'%';
  const reset=w.resetsAt;
  const exact=reset?tm(reset,true):'';
  const when=reset?'<span data-reset="'+reset+'"></span>'+(big?'<time>'+esc(exact)+'</time>':''):'Время сброса неизвестно';
  return '<div class="limit" style="--tone:'+color+'" title="'+esc((over?'Обновите данные':'Осталось '+left)+(exact?' · Сброс '+exact:''))+'"><div class="flex limit-head">'+icon(w.windowDurationMins>=1440?'calendar':'timer',17)+period(w.windowDurationMins,i)+(big?' · остаток':'')+'<div class="grow"></div><strong class="percent">'+left+'</strong></div>'+
    '<div class="bar"><i style="width:'+(over?0:pct)+'%"></i></div><div class="reset">'+icon('clock',13)+when+'</div></div>';
}
function limits(r,hero=false){
  const group=r.groups[0];
  const warn=r.error||(!group?'Нет данных о лимитах':r.allowed===false?'Codex ограничил доступ к включённому использованию':'');
  if(!group)return '<div class="reason" title="'+esc(warn)+'">'+esc(warn)+'</div>';
  return group.windows.map((w,i)=>limit(w,i,hero)).join('')+(warn?'<div class="reason">'+esc(warn)+'</div>':'');
}
const wave='<svg class="wave" viewBox="0 0 600 170" preserveAspectRatio="none" fill="none" aria-hidden="true">'+Array.from({length:28},(_,i)=>'<path d="M0 '+(120+i*2)+' C160 '+(120-i*3)+' 181 '+(6+i*5)+' 328 '+(66+i*2.7)+' S490 '+(125-i*6)+' 620 '+(2+i*4)+'" stroke="#62e7bc" opacity=".14" stroke-width=".8"/>').join('')+'</svg>';
function hero(r){
  return '<article class="hero" data-index="'+rows.indexOf(r)+'">'+wave+'<div class="flex">'+person(r)+
    '<button class="border small" data-act="open">Открыть Codex '+icon('arrow',16)+'</button>'+dots+
    '</div><div class="limits">'+limits(r,true)+'</div></article>';
}
function row(r){
  return '<article class="row" data-index="'+rows.indexOf(r)+'">'+person(r)+'<div class="limits">'+limits(r)+'</div><div class="actions">'+
    (mainPending?'<button class="border small" disabled>Проверяем…</button>':r.key?button('switch','Переключить','border small','swap'):button('refresh','Обновить','border small'))+dots+'</div></article>';
}
function renderList(){
  const q=$('search').value.trim().toLowerCase();
  const candidates=rows.filter(r=>r.slot!=='main');
  const shown=candidates.filter(r=>(label(r)+' '+(prefs.privacy?'':r.email+' '+r.workspace)+' '+r.plan).toLowerCase().includes(q));
  const minimum=(r,fn)=>Math.min(...(r.groups[0]?.windows||[]).filter(w=>!expired(w)).map(fn),Infinity);
  const sort=$('sort').value;
  const left=r=>{const v=minimum(r,remains);return Number.isFinite(v)?v:-1};
  if(sort==='left')shown.sort((a,b)=>left(b)-left(a));
  if(sort==='time')shown.sort((a,b)=>minimum(a,w=>w.resetsAt||Infinity)-minimum(b,w=>w.resetsAt||Infinity));
  if(sort==='name')shown.sort((a,b)=>label(a).localeCompare(label(b),'ru'));
  $('searchBox').hidden=$('sortBox').hidden=candidates.length<2;
  $('list').innerHTML=!candidates.length?'<button class="empty" data-act="add">'+icon('plus',20)+'Добавить ещё один аккаунт</button>':
    shown.length?shown.map(row).join(''):'<div class="empty">Ничего не найдено '+button('clear','Сбросить поиск','border small')+'</div>';
  tick();
}
function render(){
  updateHeader();
  $('other').hidden=!rows.length;
  const live=rows.find(r=>r.slot==='main');
  if(!mainPending)$('current').innerHTML=live?hero(live):'<section class="empty welcome"><div class="bigicon">'+icon('user',25)+'</div><h2>'+(rows.length?'В Codex не выбран аккаунт':'Подключите первый аккаунт')+'</h2><p>'+(rows.length?'Выберите нужный профиль ниже.':'Войдите через ChatGPT, чтобы видеть остатки лимитов и время их сброса.')+'</p>'+button('add','Добавить аккаунт','primary','plus')+'</section>';
  renderList();
}
function tick(){
  const t=now();
  const timer=$('loginTimer');
  if(timer){
    const seconds=Math.max(0,Number(timer.dataset.deadline)-t);
    timer.textContent=Math.floor(seconds/60)+':'+String(seconds%60).padStart(2,'0');
  }
  document.querySelectorAll('[data-reset]').forEach(el=>{
    const secs=Number(el.dataset.reset)-t;
    el.innerHTML=secs>0?'Сброс через <b>'+duration(secs)+'</b>':'Пора обновить';
    if(secs<=0){
      const box=el.closest('.limit');
      box.querySelector('.percent').textContent='—';
      box.querySelector('i').style.width='0';
      box.title='Время сброса наступило. Обновите данные.';
    }
  });
}
function request(op,extra={}){
  if(busy==='refresh'&&op!=='refresh'&&!queued){
    queued={op,extra};
    resumeRefresh=now()+3;
    modal('Завершаем обновление','<p>Подготавливаем выбранное действие…</p>',cancelBtn,'refresh');
    if(!preview)window.ipc.postMessage('{"op":"cancel"}');
    return;
  }
  if(busy)return;
  if(op==='refresh')resumeRefresh=0;
  $('menu').hidden=true;
  $('warning').hidden=true;
  busy=op;
  if(op==='add')modal('Получаем ссылку','<p>Ждём ответ Codex…</p>',cancelBtn,'refresh');
  else if(op==='switch')modal('Подготовка к переключению','<p>Проверяем состояние Codex…</p>',cancelBtn,'refresh');
  else if(op==='remove')modal('Выходим из профиля','<p>Ждём ответ Codex…</p>','','refresh');
  else dialog.close();
  updateHeader();
  const data={op,...extra};
  if(preview){setTimeout(()=>simulate(data),260);return}
  window.ipc.postMessage(JSON.stringify(data));
}
function simulate(a){
  if(a.op!==busy)return;
  if(a.op==='settings')Object.assign(prefs,{privacy:a.privacy,interval:a.interval});
  if(a.op==='rename')prefs.aliases[a.key]=a.label;
  if(a.op==='switch'){
    const other=rows.find(r=>r.slot===a.slot),main=rows.find(r=>r.slot==='main');
    main.slot=other.slot;other.slot='main';rows=[other,...rows.filter(r=>r!==other)];
  }
  if(a.op==='remove')rows=rows.filter(r=>r.slot!==a.slot);
  window.deliver({event:'state',rows,prefs,note:['open','add'].includes(a.op)?'В деморежиме вход и запуск отключены':''});
}
function showLoginLink(url,deadline){
  modal('Ссылка для входа',
    '<p>Скопируйте ссылку и откройте её в любом браузере на этом компьютере. После входа аккаунт появится здесь автоматически.</p>'+
    (expected&&!prefs.privacy?'<p>'+esc(expected)+'</p>':'')+
    '<input class="text loginLink" id="loginLink" aria-label="Ссылка для входа в ChatGPT" readonly spellcheck="false" autocomplete="off">'+
    '<p class="sub" id="linkHint" role="status">Не передавайте ссылку другим людям.</p>'+
    '<div class="flex loginWait">'+icon('clock',15)+'Ждём подтверждения <strong id="loginTimer"></strong></div>',
    cancelBtn+button('copyLink','Копировать ссылку','primary','copy'));
  const field=$('loginLink');
  field.value=url;
  field.onclick=()=>field.select();
  $('loginTimer').dataset.deadline=deadline;
  tick();
}
function clearLoginLink(){
  const field=$('loginLink');
  if(field){field.value='';dialog.replaceChildren()}
}
window.deliver=data=>{
  if(data.event==='loginLink'){
    if(busy==='add'&&dialog.open)showLoginLink(data.url,data.deadline);
    return;
  }
  if(data.event==='prefs'){prefs=data.prefs;updateHeader();return}
  if(data.event==='progress'){
    if(queued||dialog.open||!$('menu').hidden)return;
    if(data.rows){
      mainPending=data.mainPending;
      rows=data.rows;
      ready=true;
      render();
    }
    if(data.total>1)$('last').textContent='Проверено '+data.count+' из '+data.total;
    return;
  }
  if(data.event==='closing'){
    modal('Закрываем Codex','<p>Если Codex попросит подтвердить выход, ответьте в его окне.</p>',cancelBtn,'refresh');return;
  }
  if(data.event==='waiting'){
    modal('Ждём выхода из Codex','<p>Если окно осталось открытым, выберите «Выход» в меню Codex. Завершите отдельные сеансы Codex CLI и остановите расширения, которые его используют.</p><p>Переключение продолжится автоматически. Время ожидания — до 3 минут.</p>',cancelBtn,'refresh');
    return;
  }
  if(data.event==='checking'){
    modal('Проверяем аккаунты','<p>Сверяем текущий и выбранный профили…</p>',cancelBtn,'refresh');return;
  }
  if(data.event==='switching'){
    modal('Переключаем аккаунт','<p>Ждём подтверждения от Codex…</p>','','refresh');return;
  }
  if(data.event==='updating'){
    clearLoginLink();
    modal('Обновляем лимиты','<p>Запрашиваем данные у Codex…</p>','','refresh');return;
  }
  if(data.event!=='state')return;
  clearLoginLink();
  const op=busy;
  if(op!=='refresh'||queued)dialog.close();
  busy='';
  mainPending=false;
  const prior=new Set(rows.map(r=>r.slot));
  rows=data.rows;prefs=data.prefs;ready=true;
  if(op==='refresh'||!autoTime)autoTime=now();
  last=Math.max(0,...rows.map(r=>r.updated));
  if(queued){
    const task=queued;
    queued=null;
    render();
    request(task.op,task.extra);
    return;
  }
  let problem=data.error?data.note:'';
  if(op==='add'&&expected&&!data.error&&data.note==='Вход завершён'&&!rows.some(r=>!prior.has(r.slot)&&r.email.toLowerCase()===expected.toLowerCase())){
    problem='Проверьте адрес добавленного аккаунта. Браузер мог выбрать другой профиль.';
  }
  expected='';
  if(op==='add'||op==='switch'||op==='remove'||rows.length<3)$('search').value='';
  if(op==='switch')document.querySelector('main').scrollTop=0;
  if(problem&&problem!=='Операция отменена.'){
    $('warning').textContent=problem;
    $('warning').hidden=false;
    document.querySelector('main').scrollTop=0;
  }else if(data.note){showToast(data.note)}
  render();
};
function accountMenu(btn){
  const box=btn.getBoundingClientRect();
  const m=$('menu');
  m.innerHTML=button('details','Все лимиты','','chart')+(activeRow.key?button('rename','Переименовать','','edit'):'')+
    (activeRow.slot!=='main'&&activeRow.key?button('remove','Выйти из аккаунта','danger','remove'):'');
  m.hidden=false;
  m.style.left=(box.right-m.offsetWidth)+'px';
  m.style.top=(box.bottom+m.offsetHeight+6>innerHeight?box.top-m.offsetHeight-3:box.bottom+3)+'px';
  m.firstElementChild.focus();
}
function addDialog(){
  modal('Добавить аккаунт','<p>Получите ссылку для входа в ChatGPT и откройте её в нужном браузере. Текущий аккаунт Codex останется активным.</p>'+
    '<label for="email">Почта для сверки · необязательно</label><div class="flex"><input type="email" id="email" autocomplete="off" spellcheck="false" class="text" placeholder="name@example.com" maxlength="254">'+button('copy','Копировать','border small','copy')+'</div>'+
    '<p class="sub" id="mailHint">Можно вставить одну строку с разделителем | или ----. Используется только адрес до разделителя.</p>',
    closeBtn+button('login','Получить ссылку','primary','arrow'));
  const box=$('email');
  box.addEventListener('paste',e=>{
    e.preventDefault();
    box.value=address(e.clipboardData.getData('text/plain'));
    $('mailHint').textContent=box.value?'Из строки взят только адрес. Остальные поля отброшены.':'Адрес не распознан. Введите только электронную почту.';
  });
  box.oninput=()=>{box.value=box.value.split(/\||----/,1)[0].trim()};
  box.ondrop=e=>e.preventDefault();
  box.focus();
}
function confirmSwitch(r){
  modal('Переключить аккаунт?', '<p>В основном Codex будет выбран профиль <b>'+esc(label(r))+'</b>. История и настройки сохранятся.</p><p>Менеджер автоматически закроет настольный Codex. Сохраните работу и дождитесь завершения важных задач.</p><label class="check"><input id="launch" type="checkbox" checked>Открыть Codex после переключения</label>',
    closeBtn+button('activate','Переключить','primary','swap'));
}
function settings(){
  modal('Настройки','<label for="minutes">Обновлять лимиты</label><select class="text" id="minutes">'+[1,5,15,30,0].map(t=>'<option value="'+t+'">'+(t?t===1?'Каждую минуту':'Каждые '+t+' минут':'Только вручную')+'</option>').join('')+
    '</select><label class="check"><input type="checkbox" id="hide" '+(prefs.privacy?'checked':'')+'>Скрыть имена и адреса</label><p class="sub">Данные об остатке запрашиваются через Codex. Время сброса указано по местному времени.</p>',
    closeBtn+button('save','Сохранить','primary'));
  $('minutes').value=prefs.interval??5;
}
function details(r){
  modal(label(r),(r.error?'<p>'+esc(r.error)+'</p>':'')+r.groups.map(g=>'<h3>'+esc(g.name==='codex'?'Codex':g.name)+'</h3><div class="limits">'+g.windows.map((w,i)=>limit(w,i,true)).join('')+'</div>').join('')+
    (r.updated?'<p class="sub">Обновлено '+tm(r.updated,true)+'</p>':''),button('close','Закрыть'));
  tick();
}
function dispatch(act,btn){
  if(act==='copyLink'&&busy==='add'){
    const field=$('loginLink');
    if(!field?.value)return;
    field.focus();
    field.select();
    let copied=false;
    try {copied=document.execCommand('copy')} catch {}
    $('linkHint').textContent=copied?'Ссылка скопирована. Вставьте её в адресную строку браузера.':'Ссылка выделена. Нажмите Ctrl+C для копирования.';
    return;
  }
  if(act==='cancel'){
    if(queued){queued=null;dialog.close();return}
    clearLoginLink();
    if(preview){window.deliver({event:'state',rows,prefs});return}
    window.ipc.postMessage('{"op":"cancel"}');
    if(busy==='add'){dialog.close()}
    else if(btn){btn.disabled=true;btn.textContent='Отменяем…'}
    return;
  }
  if(busy&&busy!=='refresh')return;
  const r=activeRow;
  const info=r?{slot:r.slot,key:r.key}:{};
  switch(act){
    case 'menu':accountMenu(btn);break;
    case 'details':details(r);break;
    case 'refresh':case 'open':request(act);break;
    case 'privacy':request('settings',{interval:prefs.interval??5,privacy:!prefs.privacy});break;
    case 'settings':settings();break;
    case 'save':request('settings',{interval:Number($('minutes').value),privacy:$('hide').checked});break;
    case 'close':dialog.close();break;
    case 'add':addDialog();break;
    case 'login':{
      const input=$('email');
      expected=address(input.value);
      if(input.value&&!expected){$('mailHint').textContent='Проверьте адрес почты.';input.focus();break}
      input.value='';request('add');break;
    }
    case 'copy':{
      const input=$('email');
      if(!input.value||input.value!==address(input.value)){input.focus();break}
      input.select();
      $('mailHint').textContent=document.execCommand('copy')?'Адрес скопирован.':'Нажмите Ctrl+C для копирования адреса.';
      break;
    }
    case 'switch':confirmSwitch(r);break;
    case 'activate':request('switch',{...info,launch:$('launch').checked});break;
    case 'rename':modal('Имя аккаунта','<p>Отображается только в этом менеджере.</p><input class="text" maxlength="36" id="label" placeholder="Например, Работа" autocomplete="off">',closeBtn+button('named','Сохранить','primary'));
      $('label').value=alias(r);$('label').select();break;
    case 'named':request('rename',{...info,label:$('label').value.trim()});break;
    case 'remove':modal('Выйти из аккаунта?','<p>Codex завершит вход в отдельном профиле <b>'+esc(label(r))+'</b>. Чтобы добавить его снова, потребуется вход через браузер. Текущий аккаунт останется активным.</p>',closeBtn+button('logout','Выйти','danger'));break;
    case 'logout':request('remove',info);break;
    case 'clear':$('search').value='';renderList();break;
  }
}
function init(){
  document.querySelectorAll('[data-i]').forEach(e=>e.insertAdjacentHTML('afterbegin',icon(e.dataset.i,e.dataset.i==='settings'?19:16)));
  $('sort').onchange=renderList;
  $('search').oninput=renderList;
  const hideMenu=()=>$('menu').hidden=true;
  document.querySelector('main').onscroll=hideMenu;
  window.onresize=hideMenu;
  dialog.oncancel=e=>{if(queued||(busy&&busy!=='refresh')){e.preventDefault();if(dialog.querySelector('[data-act=cancel]'))dispatch('cancel')}};
  document.addEventListener('click',e=>{
    const btn=e.target.closest('[data-act]');
    const card=btn?.closest('[data-index]');
    const same=btn?.dataset.act==='menu'&&!$('menu').hidden&&activeRow===rows[card?.dataset.index];
    hideMenu();
    if(card)activeRow=rows[card.dataset.index];
    if(btn&&!same)dispatch(btn.dataset.act,btn);
  });
  document.addEventListener('keydown',e=>{
    if(e.key==='Escape')hideMenu();
    if(e.key==='Enter'&&e.target.id==='label')dispatch('named');
    if(e.key==='Enter'&&e.target.id==='email')dispatch('login');
    if(!dialog.open&&!busy&&e.key==='F5'){e.preventDefault();request('refresh')}
    if(!dialog.open&&e.ctrlKey&&e.code==='KeyF'){e.preventDefault();$('search').focus()}
  });
  setInterval(()=>{
    tick();
    const interval=prefs.interval??5;
    const due=interval>0&&now()-autoTime>=interval*60;
    if(!busy&&!dialog.open&&$('menu').hidden&&ready&&$('warning').hidden&&((resumeRefresh&&now()>=resumeRefresh)||due))request('refresh');
  },1000);
  if(preview){
    $('demo').textContent='Демо';
    window.deliver({event:'state',...window.previewData()});
  }else{
    $('current').innerHTML='<div class="loading">'+icon('refresh',25,'spin')+'Подключаемся к Codex…</div>';
    request('refresh');
  }
}
init();
