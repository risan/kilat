package com.x.app; import java.util.List;
@Entity public class User extends Base implements Foo<Bar> { @Override public String getName(final int x) { return this.name + "a\t"; } static final int MAX = 10; }
