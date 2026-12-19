// 只用 Dart SDK 和回环端口验证 Simple Live 的 HTTP 数据格式，无需用户配置。
import 'dart:convert';
import 'dart:io';

Future<void> main(List<String> args) async {
  try {
    await exchange(args.single).timeout(const Duration(seconds: 15));
  } catch (_) {
    exit(1);
  }
}

Future<void> exchange(String target) async {
  final http = HttpClient()..findProxy = (_) => 'DIRECT';
  final get = await http.getUrl(Uri.parse('http://$target/info'));
  final info = jsonDecode(await utf8.decoder.bind(await get.close()).join());
  if (info['type'] is! String ||
      info['name'] is! String ||
      info['version'] is! String ||
      info['port'] != 23234 ||
      info['address'] != '127.0.0.1') {
    throw FormatException();
  }

  final time = DateTime(2026, 1, 2, 3, 4, 5, 6, 7);
  final user = {
    'id': 'huya_007',
    'roomId': '007',
    'siteId': 'huya',
    'userName': '示例',
    'face': '',
  };
  final lists = {
    'follow': [
      {...user, 'tag': '关注组', 'addTime': time.toString()},
    ],
    'tag': [
      {
        'id': 'tag1',
        'tag': '关注组',
        'userId': ['huya_007'],
      },
    ],
    'history': [
      {...user, 'updateTime': time.toString()},
    ],
    'blocked_word': ['示例词'],
  };
  for (final entry in lists.entries) {
    final url = Uri.parse('http://$target/sync/${entry.key}?overlay=1');
    final post = await http.postUrl(url);
    post.headers.contentType = ContentType.json;
    post.write(jsonEncode(entry.value));
    final reply = jsonDecode(
      await utf8.decoder.bind(await post.close()).join(),
    );
    if (reply['status'] != true) throw FormatException();
  }
  http.close();

  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
  stdout.writeln(server.port);
  await for (final req in server) {
    req.response.headers.contentType = ContentType.json;
    if (req.method == 'GET' && req.uri.path == '/info') {
      req.response.write(
        jsonEncode({
          'id': 'dart-test',
          'type': 'android',
          'name': '测试设备',
          'version': '1.0.0',
          'address': '127.0.0.1',
          'port': 23234,
        }),
      );
      await req.response.close();
      continue;
    }
    final data = jsonDecode(await utf8.decoder.bind(req).join()).single;
    if (req.method != 'POST' ||
        req.uri.toString() != '/sync/follow?overlay=1' ||
        data['id'] != user['id'] ||
        data['userName'] != user['userName'] ||
        data['tag'] != '关注组' ||
        DateTime.parse(data['addTime']) != time) {
      throw FormatException();
    }
    req.response.write(jsonEncode({'status': true, 'message': 'success'}));
    await req.response.close();
    break;
  }
  await server.close(force: true);
}
