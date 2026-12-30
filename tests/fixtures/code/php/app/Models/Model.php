<?php

namespace App\Models;

use function strlen;

abstract class Model
{
    use Stamps;

    public function save(): bool { return true; }
}
