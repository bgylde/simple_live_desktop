import { hvigor } from '@ohos/hvigor';
import { appTasks, OhosAppContext, OhosPluginId } from '@ohos/hvigor-ohos-plugin';

// 发布时将预发布后缀写入包内，保留 AppScope 中独立递增的 versionCode。
const version = process.env.SIMPLE_LIVE_HARMONYOS_VERSION;
if (version) {
  hvigor.afterNodeEvaluate(node => {
    const context = node.getContext(OhosPluginId.OHOS_APP_PLUGIN) as OhosAppContext;
    if (context) {
      const config = context.getAppJsonOpt();
      config.app.versionName = version;
      context.setAppJsonOpt(config);
    }
  });
}

export default {
  system: appTasks,
  plugins: []
}
