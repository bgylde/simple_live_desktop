// 仅在旧 TV 1.6.5 的隔离副本中运行，使用旧工程的真实 Hive 适配器。
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:hive/hive.dart';
import 'package:simple_live_tv_app/models/db/follow_user.dart';
import 'package:simple_live_tv_app/models/db/history.dart';

// 模拟旧端解开 ZIP 后从 data 数组读取一行。只用内存，绝不改写 Hive 测试盒子。
Map<String, dynamic> jsonRow(Map<String, dynamic> item) {
  final bytes = utf8.encode(jsonEncode({
    'data': [item],
  }));
  final data = jsonDecode(utf8.decode(bytes))['data'] as List;
  return data.single as Map<String, dynamic>;
}

void checkLegacyJson(
  String kind,
  String timeField,
  Map<String, dynamic> Function(Map<String, dynamic>) roundTrip, {
  bool keepTag = false,
}) {
  final row = <String, dynamic>{
    'id': 'huya_519001',
    'siteId': 'huya',
    'roomId': '519001',
    'userName': '合成昵称🌙',
    'face': 'https://images.invalid/avatar.jpg@128w',
    timeField: '2025-02-03T04:05:06.789Z',
    if (timeField == 'addTime') 'tag': '合成分组',
  };

  test('$kind 保留缺省占位、显式空串和正常资料', () {
    for (final name in [' ', '', row['userName']]) {
      for (final face in [' ', '', row['face']]) {
        final input = jsonRow({...row, 'userName': name, 'face': face});
        final saved = jsonRow(roundTrip(input));
        for (final key in ['id', 'siteId', 'roomId', 'userName', 'face']) {
          expect(saved[key], input[key]);
        }
        if (keepTag) expect(saved['tag'], input['tag']);
        // 旧版 DateTime.toString 会改变分隔符，按时间值核对。
        expect(DateTime.parse(saved[timeField]), DateTime.parse(row[timeField]));
        expect(jsonRow(roundTrip(saved)), saved);
      }
    }
  });

  test('$kind 拒绝 null 或缺失的必需字符串', () {
    for (final key in ['userName', 'face']) {
      final missing = {...row}..remove(key);
      for (final invalid in [missing, {...row, key: null}]) {
        final input = jsonRow(invalid);
        expect(() => roundTrip(input), throwsA(isA<TypeError>()));
      }
    }
  });
}

void main() {
  checkLegacyJson('旧 TV 关注', 'addTime', (row) => FollowUser.fromJson(row).toJson());
  checkLegacyJson('旧 TV 历史', 'updateTime', (row) => History.fromJson(row).toJson());

  test('旧 TV 关注、历史、屏蔽词按真实数据结构往返', () async {
    final directory = Directory(Platform.environment['SIMPLE_LIVE_FIXTURE']!);
    expect(directory.listSync(), isEmpty);
    Hive.init(directory.path);
    Hive.registerAdapter(FollowUserAdapter());
    Hive.registerAdapter(HistoryAdapter());
    final follows = await Hive.openBox<FollowUser>('TVFollowUser');
    final history = await Hive.openBox<History>('TVHostiry');
    final words = await Hive.openBox<String>('TVDanmuShield');
    final origin = DateTime.utc(2025, 2, 3, 4, 5, 6, 789);
    Future<void> put(String site, String room, String label) {
      final key = '${site}_$room';
      return follows.put(key, FollowUser(
        id: key, siteId: site, roomId: room, userName: label, face: '',
        addTime: origin.toLocal(),
      ));
    }
    await put('huya', '519001', '合成关注旧称');
    await put('huya', '519001', '合成关注甲🌙');
    await put('douyu', '519002', '合成关注乙');
    await put('bilibili', '519004', '已删除');
    await follows.delete('bilibili_519004');
    for (final offset in [0, 42]) {
      await history.put('bilibili_519003', History(
        id: 'bilibili_519003', siteId: 'bilibili', roomId: '519003',
        userName: '合成历史', face: '', updateTime: origin.add(Duration(minutes: offset)),
      ));
    }
    for (final word in ['已移除', '测试屏蔽', '🍀', '/^旧正则/']) {
      await words.put(word, word);
    }
    await words.delete('已移除');
    await Hive.close();
    final verified = await Hive.openBox<FollowUser>('TVFollowUser');
    expect(verified.length, 2);
    expect(verified.get('huya_519001')?.userName, '合成关注甲🌙');
    expect(verified.get('huya_519001')?.addTime.toUtc(), origin);
    final visits = await Hive.openBox<History>('TVHostiry');
    expect(visits.length, 1);
    expect(visits.get('bilibili_519003')?.updateTime, origin.add(const Duration(minutes: 42)));
    final filters = await Hive.openBox<String>('TVDanmuShield');
    expect(filters.values.toSet(), {'测试屏蔽', '🍀', '/^旧正则/'});
    await Hive.close();
  });
}
