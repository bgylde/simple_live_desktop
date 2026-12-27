// 只定位官方扫码控件，不读取图片、表单或登录信息。返回值为视口的万分比。
// [] 等待页面加载，[0] 切换到完整页面，其余为左、上、右、下边界。
(() => {
    if (location.href === 'about:blank') return [];
    if (location.origin !== 'https://creator.douyin.com') return [0];
    const w = innerWidth, h = innerHeight;
    if (!w || !h || !document.body) return [];
    const visible = el => {
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && r.bottom > 0 && r.right > 0 &&
            r.top < h && r.left < w && getComputedStyle(el).visibility !== 'hidden';
    };
    const prompts = document.querySelectorAll('[role=dialog],iframe,[id*=captcha],[class*=captcha]');
    for (const el of prompts) {
        const r = el.getBoundingClientRect();
        if (visible(el) && r.width >= 250 && r.height >= 120 &&
            (el.tagName === 'IFRAME' || el.getAttribute('role') !== 'dialog' ||
                el.getAttribute('aria-modal') === 'true')) return [0];
    }
    // 站点的身份验证可能直接覆盖二维码，底下的图片和标签仍然留在 DOM 中。
    const labels = [];
    for (const el of document.querySelectorAll('span,p,div,h1,h2,h3,h4,strong,button,a,label,b')) {
        if (el.childElementCount || el.isContentEditable) continue;
        const title = el.textContent.trim();
        if (title === '扫码登录' && visible(el)) labels.push(el);
        if (/^(身份验证|验证身份|安全验证|请完成安全验证|请先完成身份验证|账号验证|验证手机号|短信验证|人脸验证|请完成以下验证)/.test(title)
            && visible(el)) return [0];
    }
    if (labels.length !== 1) return [];
    const label = labels[0].getBoundingClientRect();
    const x = label.left + label.width / 2;
    const candidates = [];
    for (const el of document.querySelectorAll('img,canvas,svg')) {
        const r = el.getBoundingClientRect();
        if (!visible(el) || r.width < 100 || r.width > 300 ||
            Math.abs(r.width - r.height) > 3 || Math.abs(r.left + r.width / 2 - x) > 24 ||
            r.top < label.bottom || r.top > label.bottom + 180) continue;
        if (el.tagName === 'IMG' && (!el.complete || !el.naturalWidth)) continue;
        // 允许码中心的官方图标与失效遮罩，若新弹层挡住边角则交还整个页面。
        const cover = document.elementFromPoint(r.left + 9, r.top + 9);
        if (cover && !cover.contains(el) && !el.contains(cover)) {
            const box = cover.getBoundingClientRect();
            if (box.width > r.width + 36 || box.height > r.height + 36) return [0];
        }
        const pad = 15;
        if (r.left < pad || r.top < pad || r.right + pad > w || r.bottom + pad > h) continue;
        candidates.push([ (r.left - pad) / w, (r.top - pad) / h,
            (r.right + pad) / w, (r.bottom + pad) / h ].map(n => Math.round(n * 10000)));
    }
    return candidates.length === 1 ? candidates[0] : [];
})()
