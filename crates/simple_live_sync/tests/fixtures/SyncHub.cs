// 仅用于离线互通测试。按 SyncVM 公开调用签名构造测试 Hub，使用框架自带协商和 JSON 协议。
using System;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.SignalR;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;

var builder = WebApplication.CreateSlimBuilder();
builder.Logging.ClearProviders();
builder.WebHost.UseUrls("http://127.0.0.1:0");
builder.Services.AddSignalR();
await using var app = builder.Build();
app.MapHub<SyncHub>("/sync");
#if LEGACY
Legacy.Peer.MapFile(app);
#endif
await app.StartAsync();
var address = new Uri(app.Urls.Single());
if (address.Host != "127.0.0.1") throw new InvalidOperationException();
#if LEGACY
await Legacy.Peer.Exchange(address).WaitAsync(TimeSpan.FromSeconds(12));
#else
File.WriteAllText("port", address.Port.ToString());
await Task.WhenAny(Task.Run(() => Console.ReadLine()), Task.Delay(12000));
#endif
await app.StopAsync();

public record Resp<T>(bool IsSuccess, T Data);
public record RoomUser(string ConnectionId, string App, string Platform, string Version, bool IsCreator);

public class SyncHub : Hub
{
    private const string Room = "TEST17";
    private static RoomUser creator;

    public override async Task OnDisconnectedAsync(Exception ex)
    {
        if (creator?.ConnectionId == Context.ConnectionId)
        {
            creator = null;
            await Clients.Others.SendAsync("onRoomDestroyed", Room);
        }
        await base.OnDisconnectedAsync(ex);
    }

    public async Task<Resp<string>> CreateRoom(string app, string platform, string version)
    {
        creator = new RoomUser(Context.ConnectionId, app, platform, version, true);
        await Clients.Caller.SendAsync("onUserUpdated", new[] { creator });
        return new(true, Room);
    }

    public async Task<Resp<int>> JoinRoom(string roomId, string app, string platform, string version)
    {
        if (creator == null || roomId != Room) return new(false, 0);
        var guest = new RoomUser(Context.ConnectionId, app, platform, version, false);
        await Clients.All.SendAsync("onUserUpdated", new[] { creator, guest });
#if !LEGACY
        // 另一设备已收到成员变化，在本次 JoinRoom 的 Completion 之前推送。
        var payload = JsonSerializer.Serialize(new[] {
            new { siteId = "huya", id = "huya_007", roomId = "007", userName = "甲",
                  face = "", addTime = new DateTime(2024, 2, 29).ToString("yyyy-MM-dd HH:mm:ss.M") }
        });
        await Clients.Caller.SendAsync("onFavoriteReceived", false, payload);
#endif
        return new(true, 1);
    }

    public async Task<Resp<int>> SendFavorite(string roomId, bool overlay, string content)
    {
        if (roomId != Room) return new(false, 0);
        using var doc = JsonDocument.Parse(content);
        foreach (var row in doc.RootElement.EnumerateArray())
        {
            string site = row.GetProperty("siteId").GetString();
            string id = row.GetProperty("roomId").GetString();
            if (row.GetProperty("id").GetString() != $"{site}_{id}") return new(false, 0);
            DateTime.Parse(row.GetProperty("addTime").GetString());
        }
        await Clients.Others.SendAsync("onFavoriteReceived", overlay, content);
        return new(true, 1);
    }

    public async Task<Resp<int>> SendHistory(string roomId, bool overlay, string content)
    {
        if (roomId != Room) return new(false, 0);
        using var doc = JsonDocument.Parse(content);
        foreach (var row in doc.RootElement.EnumerateArray())
            DateTime.Parse(row.GetProperty("updateTime").GetString());
        await Clients.Others.SendAsync("onHistoryReceived", overlay, content);
        return new(true, 1);
    }

    public async Task<Resp<int>> SendShieldWord(string roomId, bool overlay, string content)
    {
        if (roomId != Room || JsonSerializer.Deserialize<string[]>(content).Length == 0)
            return new(false, 0);
        await Clients.Others.SendAsync("onShieldWordReceived", overlay, content);
        return new(true, 1);
    }
}
