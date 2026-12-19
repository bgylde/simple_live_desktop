// 仅限 IPv4 回环。Models.cs 来自 UWP 原有 DTO，外层交给 SignalR.Client，
// 内层按 SyncVM / FavoriteVM 使用 Json.NET 字符串。没有账号、用户目录或真实设备标识。
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.SignalR.Client;
using Newtonsoft.Json;

namespace Legacy;

static class Peer
{
    const string Name = "合成\"星🌟\\甲";
    const string Face = "https://images.invalid/test.jpg";
    static readonly string Stamp = new DateTime(2024, 12, 31, 23, 59, 59).ToString("yyyy-MM-dd HH:mm:ss.M");
    static readonly string Favorites = JsonConvert.SerializeObject(new[] {
        new FavoriteJsonItem { SiteId = "huya", Id = "huya_007", RoomId = "007",
                               UserName = Name, Face = Face, AddTime = Stamp }
    });
    static readonly string History = JsonConvert.SerializeObject(new[] {
        new HistoryJsonItem { SiteId = "douyin", Id = "douyin_007", RoomId = "007",
                              UserName = Name, Face = null, UpdateTime = Stamp }
    });
    static readonly string Words = JsonConvert.SerializeObject(new[] { Name });
    static bool fileChecked;

    static void Check(bool ok)
    {
        if (!ok) throw new InvalidOperationException("合成数据不匹配");
    }

    static void CheckFavorites(string content)
    {
        var records = JsonConvert.DeserializeObject<List<FavoriteJsonItem>>(content);
        Check(records.Count == 2);
        var old = records.Single(r => r.SiteName == "虎牙直播");
        var local = records.Single(r => r.SiteName == "斗鱼直播");
        Check(old.RoomId == "007" && old.Id == "huya_007" && old.UserName == Name && old.Face == Face);
        Check(local.RoomId == "007" && local.Id == "douyu_007" && local.UserName == "本地");
        foreach (var row in records) DateTime.Parse(row.AddTime);
    }

    // UWP 只有 favorite.json 的文件交换。这里仅模拟 Rust 需要的 GET 与条件 PUT。
    internal static void MapFile(WebApplication app)
    {
        app.MapGet("/favorite.json", async (HttpContext ctx) => {
            ctx.Response.Headers.ETag = "\"first\"";
            await ctx.Response.WriteAsync("\ufeff" + Favorites);
        });
        app.MapPut("/favorite.json", async (HttpContext ctx) => {
            Check(ctx.Request.Headers.IfMatch == "\"first\"" && !ctx.Request.Headers.ContainsKey("Authorization"));
            Check(ctx.Request.ContentLength is > 0 and < 4096);
            using var reader = new StreamReader(ctx.Request.Body);
            CheckFavorites(await reader.ReadToEndAsync());
            fileChecked = true;
            ctx.Response.StatusCode = 204;
        });
    }

    internal static async Task Exchange(Uri address)
    {
        using var stop = new CancellationTokenSource();
        var shutdown = Task.Run(() => { Console.ReadLine(); stop.Cancel(); });
        await using var connection = new HubConnectionBuilder().WithUrl(new Uri(address, "/sync"), options => {
            options.HttpMessageHandlerFactory = _ => new HttpClientHandler { UseProxy = false, AllowAutoRedirect = false };
            options.WebSocketConfiguration = socket => socket.Proxy = null;
        }).Build();
        await connection.StartAsync();
        var joined = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        connection.On<List<RoomUser>>("onUserUpdated", users => {
            if (users.Count == 2)
                joined.SetResult(users.Single(u => u.IsCreator).ConnectionId == connection.ConnectionId);
        });
        Task<string> Incoming(string target, bool expected)
        {
            var data = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
            connection.On<bool, string>(target, (overlay, content) => {
                data.SetResult(overlay == expected ? content : null);
            });
            return data.Task.WaitAsync(stop.Token);
        }
        var favorite = Incoming("onFavoriteReceived", false);
        var history = Incoming("onHistoryReceived", true);
        var words = Incoming("onShieldWordReceived", false);
        var created = await connection.InvokeAsync<Resp<string>>("CreateRoom", "聚合直播", "windows", "1.0.0");
        Check(created.IsSuccess && created.Data == "TEST17");
        File.WriteAllText("port", address.Port.ToString());
        Check(await joined.Task.WaitAsync(stop.Token));
        async Task Send(string method, bool overlay, string content)
        {
            var result = await connection.InvokeAsync<Resp<int>>(method, created.Data, overlay, content);
            Check(result.IsSuccess && result.Data == 1);
        }
        await Send("SendFavorite", true, Favorites);
        await Send("SendHistory", false, History);
        await Send("SendShieldWord", true, Words);
        CheckFavorites(await favorite);
        var records = JsonConvert.DeserializeObject<List<HistoryJsonItem>>(await history);
        Check(records.Count == 2);
        var old = records.Single(r => r.SiteName == "抖音直播");
        Check(old.RoomId == "007" && old.UserName == Name && old.UpdateTime == Stamp);
        Check(records.Single(r => r.SiteName == "斗鱼直播").UserName == "本地");
        foreach (var row in records) DateTime.Parse(row.UpdateTime);
        var terms = JsonConvert.DeserializeObject<List<string>>(await words);
        Check(terms.SequenceEqual(new[] { "本地", Name }) && fileChecked);
        File.WriteAllText("verified", "ok");
        await shutdown;
    }
}
