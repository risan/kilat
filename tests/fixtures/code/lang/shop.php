<!DOCTYPE html>
<div class="<?= $class ?>">Hello <?php echo $name; ?></div>
<?php

declare(strict_types=1);

namespace App\Models;

use App\Contracts\HasName as Named;
use Illuminate\Support\{Arr, Str};

/**
 * @param array<string> $items the items
 * @return static
 */
#[Attribute(flags: 1)]
final class User extends \Base\Model implements Named
{
    use HasFactory;

    public const string DEFAULT_ROLE = 'guest';
    private ?int $age = null;

    public function __construct(private readonly string $name, protected int|float $x = 1.5)
    {
        parent::__construct();
        $this->name = "Hi {$name->first()} and $x[0] $x->y \$no ${z}";
        self::$count++;
        static::boot(name: 'x');
    }

    public function label(): string
    {
        $fn = fn (int $a): int => $a * 2;
        return match (true) {
            $this->age > 18 => User::class,
            $a instanceof Foo => Status::Active,
            default => strlen($this->name) ? FOO : null,
        };
    }
}

enum Status: string
{
    case Active = 'active';
}

$sql = <<<SQL
    SELECT * FROM users WHERE id = {$user->id} AND x = $x
    SQL;
$raw = <<<'EOT'
no $vars here
EOT;
# old comment
// comment ?> <b>html</b> <?php
if ($a and !isset($b['k'])) { return new User('x'); }
