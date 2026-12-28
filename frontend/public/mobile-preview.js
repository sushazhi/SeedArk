/* 移动版预览页脚本（独立静态文件，由 public/mobile.html 以同源 <script src> 引入）。
 * CSP 为 script-src 'self'，内联脚本会被拦截，因此保持外部同源静态资源形式（见缺陷 #21）。
 */
;(function () {
  // 真机小屏直接看应用本体，手机壳只在宽屏演示时出现
  if (window.matchMedia('(max-width: 700px)').matches && 'ontouchstart' in window) {
    location.replace('./index.html')
    return
  }
  var device = document.getElementById('device')
  if (!device) return
  var fit = function () {
    var s = Math.min(1, (innerHeight - 150) / device.offsetHeight, (innerWidth - 40) / device.offsetWidth)
    device.style.transform = 'scale(' + s + ')'
    device.style.marginBlock = -(device.offsetHeight * (1 - s) / 2) + 'px'
  }
  fit()
  addEventListener('resize', fit)
})()
