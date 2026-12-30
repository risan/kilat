using System.Text;
namespace App.Models;
/// <summary>A user</summary>
[Serializable]
public sealed class User : Base<User>, IEntity
{
    private readonly ILogger _log = null;
    public string Name { get; set; } = "x";
    [JsonPropertyName("n")] public int? Age { get; init; }
    public async Task<List<User>> LoadAsync(int id, CancellationToken token = default)
    {
        var sql = @"SELECT ""a""
            FROM users"; var x = $"Hi {Name.ToUpper()} {{raw}} {id:000}\n";
        if (id is > 0 and not 5) return await _db.Users.Where(u => u.Id == id).ToListAsync(token);
        var user = new User { Name = "b", Age = 1 };
        throw new ArgumentException(nameof(id)); // done
    }
    #region Help
    const int MAX_SIZE = 1_000; char c = '\''; var raw = """a "b" c""";
}
